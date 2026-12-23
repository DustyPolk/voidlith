//! Atlas-backed Light Cookies for direct lighting and placed lights (ADR-0001).

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::sim::lights::LightId;
use voidlith::assets::pack_aux_alpha;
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
    h
}

/// Adds a 32x32 flat white lit tile sprite (fits even on 64x64 atlas pages).
fn white_tile(h: &mut Headless) -> Sprite {
    let rgba = [220u8, 220, 220, 255].repeat(32 * 32);
    h.renderer.add_sprite(32, 32, &rgba, None, (0, 0)).unwrap()
}

/// Draws a 3x3 grid of 32x32 white tiles covering the full 96x96 view.
fn draw_backdrop(f: &mut Frame, tile: Sprite) {
    for gy in 0..3 {
        for gx in 0..3 {
            f.sprite(tile, Vec2::new((gx * 32) as f32, (gy * 32) as f32)).layer(1);
        }
    }
}

/// Reads an RGB pixel from an `(w, h, rgba)` image.
fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn luma(rgb: [u8; 3]) -> u32 {
    rgb[0] as u32 + rgb[1] as u32 + rgb[2] as u32
}

/// Builds a 16x16 4-quadrant stained-glass cookie:
/// - top-left: red opaque
/// - top-right: green opaque
/// - bottom-left: blue opaque
/// - bottom-right: transparent (alpha = 0, RGB = magenta to catch non-premultiplied bleed)
fn quadrant_cookie(r: &mut Renderer) -> Sprite {
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for y in 0..16u32 {
        for x in 0..16u32 {
            let color = match (x < 8, y < 8) {
                (true, true) => [255, 0, 0, 255],
                (false, true) => [0, 255, 0, 255],
                (true, false) => [0, 0, 255, 255],
                (false, false) => [255, 0, 255, 0],
            };
            let i = ((y * 16 + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&color);
        }
    }
    r.add_sprite(16, 16, &rgba, None, (0, 0)).unwrap()
}

/// Builds a circular dome sprite (radius `r`) with outward spherical normals and custom `aux.a`.
fn dome_sprite(h: &mut Headless, r: i32, rgb: [u8; 3], aux_alpha: u8) -> Sprite {
    let size = (r * 2 + 1) as u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let mut aux = vec![0u8; (size * size * 4) as usize];
    for y in 0..size as i32 {
        for x in 0..size as i32 {
            let dx = (x - r) as f32 / r as f32;
            let dy = (y - r) as f32 / r as f32;
            let d2 = dx * dx + dy * dy;
            let i = ((y as u32 * size + x as u32) * 4) as usize;
            if d2 <= 1.0 {
                rgba[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
                let nx = ((dx * 0.9 * 0.5 + 0.5) * 255.0).round() as u8;
                let ny = ((dy * 0.9 * 0.5 + 0.5) * 255.0).round() as u8;
                aux[i..i + 4].copy_from_slice(&[nx, ny, 0, aux_alpha]);
            } else {
                aux[i..i + 4].copy_from_slice(&[128, 128, 0, 0]);
            }
        }
    }
    h.renderer.add_sprite(size, size, &rgba, Some(&aux), (r, r)).unwrap()
}

#[test]
fn point_light_cookie_projects_stained_glass_quadrants_rotates_and_darkens_outside_bounds() {
    let mut h = headless(256, 4);
    let tile = white_tile(&mut h);
    let cookie = quadrant_cookie(&mut h.renderer);
    let center = Vec2::new(48.0, 48.0);

    // Unrotated point light cookie across [-40, +40].
    {
        let mut f = h.renderer.begin_frame();
        f.camera(center);
        draw_backdrop(&mut f, tile);
        f.light(Light::point(center, 40.0).color(Color::WHITE).intensity(1.0).shadow(Shadow::None).cookie(cookie));
    }
    h.render();
    let unrot = h.renderer.read_buffer(BufferView::Light);

    // Sample the four quadrants around center (48, 48): offset +/-12 px.
    let tl = px(&unrot, 36, 36);
    let tr = px(&unrot, 60, 36);
    let bl = px(&unrot, 36, 60);
    let br = px(&unrot, 60, 60);
    assert!(tl[0] > 100 && tl[1] < 10 && tl[2] < 10, "top-left should be red: {tl:?}");
    assert!(tr[1] > 100 && tr[0] < 10 && tr[2] < 10, "top-right should be green: {tr:?}");
    assert!(bl[2] > 100 && bl[0] < 10 && bl[1] < 10, "bottom-left should be blue: {bl:?}");
    assert_eq!(br, [0, 0, 0], "bottom-right transparent quadrant must block light: {br:?}");

    // Rotate +90 deg clockwise (+FRAC_PI_2): top-left (red) moves to top-right,
    // top-right (green) moves to bottom-right, bottom-left (blue) moves to top-left,
    // bottom-right (transparent) moves to bottom-left.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(center);
        draw_backdrop(&mut f, tile);
        f.light(
            Light::point(center, 40.0)
                .color(Color::WHITE)
                .intensity(1.0)
                .shadow(Shadow::None)
                .cookie(cookie)
                .cookie_angle(FRAC_PI_2),
        );
    }
    h.render();
    let rot = h.renderer.read_buffer(BufferView::Light);
    let r_tl = px(&rot, 36, 36);
    let r_tr = px(&rot, 60, 36);
    let r_br = px(&rot, 60, 60);
    let r_bl = px(&rot, 36, 60);
    assert!(r_tr[0] > 100 && r_tr[1] < 10 && r_tr[2] < 10, "rotated top-right should be red: {r_tr:?}");
    assert!(r_br[1] > 100 && r_br[0] < 10 && r_br[2] < 10, "rotated bottom-right should be green: {r_br:?}");
    assert!(r_tl[2] > 100 && r_tl[0] < 10 && r_tl[1] < 10, "rotated top-left should be blue: {r_tl:?}");
    assert_eq!(r_bl, [0, 0, 0], "rotated bottom-left should be transparent/dark: {r_bl:?}");

    // Scale 0.4 shrinks the cookie footprint to [-16, +16] inside the 40 px light radius:
    // inside at +/-8 px is still bright, outside at +/-24 px (still inside light radius 40) is dark.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(center);
        draw_backdrop(&mut f, tile);
        f.light(Light::point(center, 40.0).color(Color::WHITE).intensity(1.0).shadow(Shadow::None).cookie(cookie).cookie_scale(0.4));
    }
    h.render();
    let scaled = h.renderer.read_buffer(BufferView::Light);
    assert!(luma(px(&scaled, 40, 40)) > 100, "inside scaled cookie bounds should be lit: {:?}", px(&scaled, 40, 40));
    assert_eq!(px(&scaled, 24, 48), [0, 0, 0], "outside scaled cookie bounds must be dark");
    assert_eq!(px(&scaled, 72, 48), [0, 0, 0], "outside scaled cookie bounds must be dark");
}

#[test]
fn sprite_white_zero_id_works_as_a_cookie_and_no_cookie_is_bit_identical() {
    let mut h = headless(256, 4);
    let tile = white_tile(&mut h);
    let center = Vec2::new(48.0, 48.0);

    let render_light = |h: &mut Headless, light: Light| {
        {
            let mut f = h.renderer.begin_frame();
            f.camera(center);
            draw_backdrop(&mut f, tile);
            f.light(light);
        }
        h.render();
        h.renderer.read_final()
    };

    let base_light = Light::point(center, 40.0).color(Color::hex(0xffc080)).intensity(1.0).shadow(Shadow::None);
    let a = render_light(&mut h, base_light);
    let b = render_light(&mut h, base_light);
    assert_eq!(a.2, b.2, "no-cookie lights are deterministic and bit-identical");

    // Invalid/unallocated sprite ID falls back cleanly to unmodulated light.
    let invalid = render_light(&mut h, base_light.cookie(Sprite(9999)));
    assert_eq!(invalid.2, a.2, "invalid sprite ID ignores cookie cleanly");

    // Sprite::WHITE is Sprite(0); attaching it with cookie_scale(0.4) MUST project a bounded square
    // (proving 0 is NOT conflated with "no cookie").
    let white_sq = render_light(&mut h, base_light.cookie(Sprite::WHITE).cookie_scale(0.4));
    assert_eq!(px(&white_sq, 48, 48), px(&a, 48, 48), "center inside Sprite::WHITE cookie matches unmodulated light");
    assert_eq!(px(&white_sq, 24, 48), [0, 0, 0], "outside Sprite::WHITE scaled bounds is dark (not ignored as sentinel 0)");
    assert!(luma(px(&a, 24, 48)) > 20, "baseline light without cookie still reaches x=24");
}

#[test]
fn spot_light_cookie_maps_across_cone_and_darkens_outside_bounds() {
    let mut h = headless(256, 4);
    let tile = white_tile(&mut h);
    let center = Vec2::new(48.0, 48.0);

    // 16x16 stained-glass lancet cookie:
    // near-left = red, near-right = green, far-left = blue, far-right = yellow.
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for y in 0..16u32 {
        for x in 0..16u32 {
            let color = match (x < 8, y < 8) {
                (true, true) => [255, 0, 0, 255],
                (false, true) => [0, 255, 0, 255],
                (true, false) => [0, 0, 255, 255],
                (false, false) => [255, 255, 0, 255],
            };
            let i = ((y * 16 + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&color);
        }
    }
    let cookie = h.renderer.add_sprite(16, 16, &rgba, None, (0, 0)).unwrap();

    let base_spot = Light::spot(Vec2::new(48.0, 8.0), 80.0, Vec2::Y, 0.7).edge(0.05).color(Color::WHITE).intensity(1.0).shadow(Shadow::None);

    // Baseline spot without cookie reaches both near-apex and wide cone flanks.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(center);
        draw_backdrop(&mut f, tile);
        f.light(base_spot);
    }
    h.render();
    let plain = h.renderer.read_buffer(BufferView::Light);
    assert!(luma(px(&plain, 48, 16)) > 100, "plain spot illuminates near apex");
    assert!(luma(px(&plain, 30, 48)) > 100, "plain spot illuminates left cone flank");

    // Full-cone spot cookie: maps lateral width and radial distance across all 4 quadrants.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(center);
        draw_backdrop(&mut f, tile);
        f.light(base_spot.cookie(cookie));
    }
    h.render();
    let projected = h.renderer.read_buffer(BufferView::Light);
    let near_l = px(&projected, 38, 30);
    let near_r = px(&projected, 58, 30);
    let far_l = px(&projected, 34, 62);
    let far_r = px(&projected, 62, 62);
    assert!(near_l[0] > 100 && near_l[1] < 10 && near_l[2] < 10, "spot near-left should be red: {near_l:?}");
    assert!(near_r[1] > 100 && near_r[0] < 10 && near_r[2] < 10, "spot near-right should be green: {near_r:?}");
    assert!(far_l[2] > 70 && far_l[0] < 10 && far_l[1] < 10, "spot far-left should be blue: {far_l:?}");
    assert!(far_r[0] > 70 && far_r[1] > 70 && far_r[2] < 10, "spot far-right should be yellow: {far_r:?}");

    // Shrinking cookie_scale to 0.4 keeps the cone center lit while darkening near-apex & flanks.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(center);
        draw_backdrop(&mut f, tile);
        f.light(base_spot.cookie(cookie).cookie_scale(0.4));
    }
    h.render();
    let shrunk = h.renderer.read_buffer(BufferView::Light);
    assert!(luma(px(&shrunk, 48, 48)) > 100, "cone center stays lit: {:?}", px(&shrunk, 48, 48));
    assert_eq!(px(&shrunk, 48, 16), [0, 0, 0], "near-apex outside scaled spot cookie must be dark");
    assert_eq!(px(&shrunk, 30, 48), [0, 0, 0], "flank outside scaled spot cookie must be dark");
}

#[test]
fn cookie_modulates_diffuse_specular_and_rim_without_lifting_blocked_areas() {
    let mut h = headless(256, 4);
    h.renderer.settings.specular_strength = 1.6;
    h.renderer.settings.specular_shininess = 20.0;
    h.renderer.settings.rim_strength = 2.0;

    let dome = dome_sprite(&mut h, 10, [36, 36, 42], pack_aux_alpha(false, 1.0));
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for y in 0..16u32 {
        for x in 0..16u32 {
            let color = if x < 8 { [0, 255, 0, 255] } else { [0, 0, 0, 255] };
            let i = ((y * 16 + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&color);
        }
    }
    let half_green = h.renderer.add_sprite(16, 16, &rgba, None, (0, 0)).unwrap();

    let center = Vec2::new(48.0, 48.0);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(center);
        f.sprite(dome, Vec2::new(26.0, 48.0)).layer(10);
        f.sprite(dome, Vec2::new(70.0, 48.0)).layer(10);
        f.light(Light::point(center, 64.0).height(8.0).color(Color::WHITE).intensity(1.2).shadow(Shadow::None).cookie(half_green));
    }
    h.render();
    let img = h.renderer.read_final();

    // Left dome (in green half) has strong green diffuse/specular/rim highlight
    // (HDR green specular+rim rolls slightly toward white in soft_clip, staying strongly green-dominant).
    let left_peak = (16..=36u32).map(|x| px(&img, x, 48)).max_by_key(|c| c[1]).unwrap();
    assert!(
        left_peak[1] > 180 && left_peak[1] > left_peak[0] + 100 && left_peak[1] > left_peak[2] + 100,
        "left dome gets strong green specular/rim: {left_peak:?}"
    );

    // Right dome (in black half) must be completely dark (zero diffuse, zero specular/rim, zero spec_lift).
    let right_peak = (60..=80u32).map(|x| luma(px(&img, x, 48))).max().unwrap();
    assert_eq!(right_peak, 0, "blocked cookie half must produce zero diffuse/specular/rim/spec_lift");
}

#[test]
fn directional_light_cookie_tiles_world_space_scales_scrolls_and_uses_default_tile_size() {
    let mut h = headless(256, 4);
    let tile = white_tile(&mut h);
    let center = Vec2::new(48.0, 48.0);

    // 16x16 canopy cookie: left half bright white, right half dark opaque black.
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for y in 0..16u32 {
        for x in 0..16u32 {
            let color = if x < 8 { [255, 255, 255, 255] } else { [0, 0, 0, 255] };
            let i = ((y * 16 + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&color);
        }
    }
    let canopy = h.renderer.add_sprite(16, 16, &rgba, None, (0, 0)).unwrap();

    let render_dir = |h: &mut Headless, light: Light| {
        {
            let mut f = h.renderer.begin_frame();
            f.camera(center);
            draw_backdrop(&mut f, tile);
            f.light(light);
        }
        h.render();
        h.renderer.read_buffer(BufferView::Light)
    };

    // Default tile size = 64 px; non-positive cookie_scale(0.0) falls back to 64 px identically.
    let base = Light::directional(Vec2::Y).color(Color::WHITE).intensity(0.9).shadow(Shadow::None).cookie(canopy);
    let default_img = render_dir(&mut h, base);
    let zero_scale_img = render_dir(&mut h, base.cookie_scale(0.0));
    assert_eq!(default_img.2, zero_scale_img.2, "non-positive directional cookie_scale falls back to default 64 px");

    // At 64 px tile period: x=16 (u=0.25) bright, x=48 (u=0.75) dark, x=80 (u=1.25->0.25) bright.
    assert!(luma(px(&default_img, 16, 48)) > 300, "first tile bright half: {:?}", px(&default_img, 16, 48));
    assert_eq!(px(&default_img, 48, 48), [0, 0, 0], "first tile dark half");
    assert_eq!(px(&default_img, 80, 48), px(&default_img, 16, 48), "second tile wraps seamlessly");

    // cookie_scale(32.0) halves tile period: bright at x=8, 40, 72; dark at x=24, 56, 88.
    let tiled32 = render_dir(&mut h, base.cookie_scale(32.0));
    for x in [8u32, 40, 72] {
        assert!(luma(px(&tiled32, x, 48)) > 300, "32px tile bright at x={x}: {:?}", px(&tiled32, x, 48));
    }
    for x in [24u32, 56, 88] {
        assert_eq!(px(&tiled32, x, 48), [0, 0, 0], "32px tile dark at x={x}");
    }

    // cookie_offset(16.0, 0.0) scrolls the 32 px canopy pattern by half a tile, inverting bright/dark.
    let scrolled = render_dir(&mut h, base.cookie_scale(32.0).cookie_offset(Vec2::new(16.0, 0.0)));
    for x in [8u32, 40, 72] {
        assert_eq!(px(&scrolled, x, 48), [0, 0, 0], "scrolled tile dark at x={x}");
    }
    for x in [24u32, 56, 88] {
        assert!(luma(px(&scrolled, x, 48)) > 300, "scrolled tile bright at x={x}: {:?}", px(&scrolled, x, 48));
    }
}

#[test]
fn adjacent_bright_sprites_never_bleed_into_clamped_or_wrapped_cookies() {
    let mut h = headless(64, 4);
    let tile = white_tile(&mut h);
    let center = Vec2::new(48.0, 48.0);

    let magenta = [255u8, 0, 255, 255].repeat(16 * 16);
    let white = [255u8, 255, 255, 255].repeat(16 * 16);
    let mut cookie_rgba = vec![0u8; 16 * 16 * 4];
    for y in 0..16u32 {
        for x in 0..16u32 {
            let inside = (3..13).contains(&x) && (3..13).contains(&y);
            let color = if inside { [0, 255, 0, 255] } else { [0, 0, 0, 255] };
            let i = ((y * 16 + x) * 4) as usize;
            cookie_rgba[i..i + 4].copy_from_slice(&color);
        }
    }

    // Pack bright magenta and white sprites immediately around the dark-bordered green cookie on the same page.
    let _left = h.renderer.add_sprite(16, 16, &magenta, None, (0, 0)).unwrap();
    let cookie = h.renderer.add_sprite(16, 16, &cookie_rgba, None, (0, 0)).unwrap();
    let _right = h.renderer.add_sprite(16, 16, &white, None, (0, 0)).unwrap();
    let _below_a = h.renderer.add_sprite(16, 16, &magenta, None, (0, 0)).unwrap();
    let _below_b = h.renderer.add_sprite(16, 16, &white, None, (0, 0)).unwrap();

    for light in [
        Light::point(center, 44.0).color(Color::WHITE).intensity(0.9).shadow(Shadow::None).cookie(cookie),
        Light::directional(Vec2::Y).color(Color::WHITE).intensity(0.9).shadow(Shadow::None).cookie(cookie).cookie_scale(32.0),
    ] {
        {
            let mut f = h.renderer.begin_frame();
            f.camera(center);
            draw_backdrop(&mut f, tile);
            f.light(light);
        }
        h.render();
        let img = h.renderer.read_buffer(BufferView::Light);
        let mut max_g = 0u8;
        for y in 0..H {
            for x in 0..W {
                let c = px(&img, x, y);
                assert_eq!((c[0], c[2]), (0, 0), "neighbor bleed at ({x}, {y}): {c:?}");
                max_g = max_g.max(c[1]);
            }
        }
        assert!(max_g > 150, "green cookie center must project brightly: max_g={max_g}");
    }
}

#[test]
fn cookie_on_grown_atlas_page_projects_after_rebind_atlas() {
    let mut h = headless(64, 8);
    let tile = white_tile(&mut h);
    let center = Vec2::new(48.0, 48.0);

    // Render an initial frame while the atlas only has page 0.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(center);
        draw_backdrop(&mut f, tile);
        f.light(Light::point(center, 36.0).color(Color::WHITE).intensity(0.9).shadow(Shadow::None));
    }
    h.render();

    // Fill page 0 and page 1 with 32x32 red filler sprites so the atlas grows to multiple pages.
    let red32 = [255u8, 0, 0, 255].repeat(32 * 32);
    for _ in 0..6 {
        h.renderer.add_sprite(32, 32, &red32, None, (0, 0)).unwrap();
    }

    // Add a cyan cookie sprite on page 1+.
    let cyan16 = [0u8, 255, 255, 255].repeat(16 * 16);
    let cookie_on_new_page = h.renderer.add_sprite(16, 16, &cyan16, None, (0, 0)).unwrap();

    // Render using the new cookie; LightPass::rebind_atlas must update the atlas D2Array view.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(center);
        draw_backdrop(&mut f, tile);
        f.light(Light::point(center, 36.0).color(Color::WHITE).intensity(0.9).shadow(Shadow::None).cookie(cookie_on_new_page));
    }
    h.render();
    let img = h.renderer.read_buffer(BufferView::Light);
    let mid = px(&img, 48, 48);
    assert!(mid[0] < 10 && mid[1] > 150 && mid[2] > 150, "cookie on grown atlas page must project cyan: {mid:?}");
}

#[test]
fn placed_light_with_cookie_projects_and_hashes_deterministically() {
    #[derive(Clone)]
    struct PlacedCookieGame {
        tile: Sprite,
        cookie: Sprite,
        lamp: LightId,
    }

    impl PlacedCookieGame {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.gfx.settings.lighting = true;
            ctx.gfx.settings.ambient = Color::BLACK;
            (ctx.gfx.settings.sky_top, ctx.gfx.settings.sky_bottom) = (Color::BLACK, Color::BLACK);
            let tile_rgba = [220u8, 220, 220, 255].repeat(32 * 32);
            let tile = ctx.gfx.add_sprite(32, 32, &tile_rgba, None, (0, 0)).unwrap();
            let cookie = quadrant_cookie(ctx.gfx);
            let lamp = ctx
                .lights
                .place(
                    Light::point(Vec2::new(48.0, 48.0), 40.0)
                        .color(Color::WHITE)
                        .intensity(1.0)
                        .shadow(Shadow::None)
                        .cookie(cookie)
                        .cookie_angle(0.0)
                        .cookie_scale(1.0)
                        .cookie_offset(Vec2::ZERO),
                )
                .unwrap();
            PlacedCookieGame { tile, cookie, lamp }
        }
    }

    impl Game for PlacedCookieGame {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(48.0, 48.0));
            draw_backdrop(f, self.tile);
        }
    }

    let mut cfg = Config::new("placed_cookie");
    cfg.gfx = GfxConfig {
        virtual_size: (W, H),
        guard: 8,
        max_sprites: 128,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = HeadlessGame::new(&cfg, 1, PlacedCookieGame::init).unwrap();
    h.step();
    let placed_img = h.engine.renderer.read_buffer(BufferView::Light);

    let tl = px(&placed_img, 36, 36);
    let tr = px(&placed_img, 60, 36);
    let bl = px(&placed_img, 36, 60);
    let br = px(&placed_img, 60, 60);
    assert!(tl[0] > 100 && tl[1] < 10 && tl[2] < 10, "placed light top-left red: {tl:?}");
    assert!(tr[1] > 100 && tr[0] < 10 && tr[2] < 10, "placed light top-right green: {tr:?}");
    assert!(bl[2] > 100 && bl[0] < 10 && bl[1] < 10, "placed light bottom-left blue: {bl:?}");
    assert_eq!(br, [0, 0, 0], "placed light bottom-right dark: {br:?}");

    // Snapshot, mutate cookie properties, verify state hash changes, then restore.
    let lamp = h.engine.game.lamp;
    let cookie = h.engine.game.cookie;
    let saved = h.engine.snapshot();
    let hash_before = h.engine.state_hash();

    let l = h.engine.lights.get_mut(lamp).unwrap();
    l.cookie_angle = FRAC_PI_2;
    l.cookie_scale = 0.6;
    l.cookie_offset = Vec2::new(0.1, -0.1);
    let hash_after = h.engine.state_hash();
    assert_ne!(hash_before, hash_after, "changing cookie parameters must change StateHash");

    h.engine.restore(&saved).unwrap();
    let restored = h.engine.lights.get(lamp).unwrap();
    assert_eq!(restored.cookie, Some(cookie));
    assert_eq!(restored.cookie_angle, 0.0);
    assert_eq!(restored.cookie_scale, 1.0);
    assert_eq!(restored.cookie_offset, Vec2::ZERO);
    assert_eq!(h.engine.state_hash(), hash_before);
}

struct TempDir(PathBuf);

impl TempDir {
    fn copy_engine_shaders(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("voidlith-cookies-{tag}-{}", std::process::id()));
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
fn engine_shader_hot_reload_recompiles_light_cookie_wgsl_cleanly() {
    let dir = TempDir::copy_engine_shaders("reload");
    thread_local! {
        static SHADER_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    }
    SHADER_DIR.with(|d| *d.borrow_mut() = Some(dir.0.clone()));

    #[derive(Clone)]
    struct HotCookieGame {
        tile: Sprite,
        cookie: Sprite,
    }

    impl HotCookieGame {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.hot_reload.enabled = true;
            let shader_dir = SHADER_DIR.with(|d| d.borrow().clone());
            ctx.gfx.set_engine_shader_dir(shader_dir);
            ctx.gfx.settings.lighting = true;
            ctx.gfx.settings.ambient = Color::BLACK;
            (ctx.gfx.settings.sky_top, ctx.gfx.settings.sky_bottom) = (Color::BLACK, Color::BLACK);
            let tile_rgba = [220u8, 220, 220, 255].repeat(32 * 32);
            let tile = ctx.gfx.add_sprite(32, 32, &tile_rgba, None, (0, 0)).unwrap();
            let green = [0u8, 255, 0, 255].repeat(8 * 8);
            let cookie = ctx.gfx.add_sprite(8, 8, &green, None, (0, 0)).unwrap();
            HotCookieGame { tile, cookie }
        }
    }

    impl Game for HotCookieGame {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(48.0, 48.0));
            draw_backdrop(f, self.tile);
            f.light(Light::point(Vec2::new(48.0, 48.0), 40.0).color(Color::WHITE).intensity(0.9).shadow(Shadow::None).cookie(self.cookie));
        }
    }

    let mut cfg = Config::new("hot_cookie");
    cfg.gfx = GfxConfig {
        virtual_size: (W, H),
        guard: 8,
        max_sprites: 128,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = HeadlessGame::new(&cfg, 1, HotCookieGame::init).unwrap();
    h.step();
    let before = px(&h.engine.renderer.read_buffer(BufferView::Light), 48, 48);
    assert!(before[1] > 150 && before[0] < 10 && before[2] < 10, "before reload should be green: {before:?}");

    // Edit `light_cookie.wgsl` to swizzle `.grb` on clamped samples; engine hot reload recompiles it + `light.wgsl`.
    dir.edit("light_cookie.wgsl", "return mix(c0, c1, f.y);", "return mix(c0, c1, f.y).grb;");
    for _ in 0..31 {
        h.step();
    }
    assert!(h.engine.renderer.shader_errors().is_empty(), "clean reload has no errors: {:?}", h.engine.renderer.shader_errors());
    let after = px(&h.engine.renderer.read_buffer(BufferView::Light), 48, 48);
    assert!(after[0] > 150 && after[1] < 10 && after[2] < 10, "after reload should swizzle green -> red: {after:?}");
}
