//! 2.5D Blinn-Phong specular, grazing rim lighting, wet ground glint, `aux_atlas.a` 1+7 bit
//! packing, `SpriteBuilder::gloss`, `MaterialOut::gloss`, and `BufferView::Gloss`
//! (SPEC.md sections 9.1 & 9.4).

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::assets::pack_aux_alpha;
use voidlith::gfx::BufferView;
use voidlith::sim::weather::Readings;

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 128, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.03, 0.03, 0.04);
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn luma(rgb: [u8; 3]) -> u32 {
    rgb[0] as u32 + rgb[1] as u32 + rgb[2] as u32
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
fn aux_alpha_1_plus_7_pack_preserves_occluder_and_gloss_and_reads_back_in_gloss_view() {
    let mut h = renderer();
    let px8 = [40u8, 40, 48, 255].repeat(8 * 8);
    // Both occluder (bit 7) AND gloss 0.8 (bits 0..6) packed into aux.a.
    let occ_and_gloss = [128u8, 128, 0, pack_aux_alpha(true, 0.8)].repeat(8 * 8);
    // Gloss-only (no occluder): gloss 0.5.
    let gloss_only = [128u8, 128, 0, pack_aux_alpha(false, 0.5)].repeat(8 * 8);
    // Plain sprite using `.gloss(0.9)` + `.crop(6, 6)` + `.silhouette(Color::RED)`.
    let plain = h.renderer.add_sprite(8, 8, &px8, None, (0, 0)).unwrap();
    let s_both = h.renderer.add_sprite(8, 8, &px8, Some(&occ_and_gloss), (0, 0)).unwrap();
    let s_gloss = h.renderer.add_sprite(8, 8, &px8, Some(&gloss_only), (0, 0)).unwrap();

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.sprite(s_both, Vec2::new(16.0, 28.0)).layer(10);
        f.sprite(s_gloss, Vec2::new(40.0, 28.0)).layer(10);
        f.sprite(plain, Vec2::new(64.0, 28.0)).layer(10).crop(6, 6).gloss(0.9).silhouette(Color::rgb8(255, 0, 0));
    }
    h.render();

    let mat = h.renderer.read_buffer(BufferView::Material);
    let gloss = h.renderer.read_buffer(BufferView::Gloss);

    // s_both: occluder = 255 (green), gloss ~= 0.8 * 255 = 204
    assert_eq!(px(&mat, 20, 32)[1], 255, "s_both casts shadow");
    assert!((px(&gloss, 20, 32)[0] as i32 - 204).abs() <= 4, "s_both gloss: {:?}", px(&gloss, 20, 32));

    // s_gloss: NOT an occluder (green == 0), gloss ~= 0.5 * 255 = 128
    assert_eq!(px(&mat, 44, 32)[1], 0, "s_gloss does not cast shadow");
    assert!((px(&gloss, 44, 32)[0] as i32 - 128).abs() <= 4, "s_gloss gloss: {:?}", px(&gloss, 44, 32));

    // plain with .crop(6, 6).gloss(0.9).silhouette(...): cropped width 6, gloss ~= 230 inside crop, 0 outside.
    assert!((px(&gloss, 66, 30)[0] as i32 - 230).abs() <= 3, "sprite builder gloss: {:?}", px(&gloss, 66, 30));
    assert_eq!(px(&gloss, 71, 30)[0], 0, "crop preserved alongside gloss and silhouette");
}

#[test]
fn light_height_moves_specular_glint_across_beveled_dome_and_lifts_dark_metal() {
    let mut h = renderer();
    h.renderer.settings.specular_strength = 1.5;
    h.renderer.settings.specular_shininess = 28.0;
    // Dark iron dome (albedo ~35/255) with full gloss vs matte dome with 0 gloss.
    let glossy = dome_sprite(&mut h, 10, [35, 35, 42], pack_aux_alpha(false, 1.0));
    let matte = dome_sprite(&mut h, 10, [35, 35, 42], 0);

    let render_at_height = |h: &mut Headless, light_height: f32| {
        {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            f.sprite(glossy, Vec2::new(30.0, 32.0)).layer(10);
            f.sprite(matte, Vec2::new(66.0, 32.0)).layer(10);
            f.light(Light::point(Vec2::new(10.0, 32.0), 120.0).height(light_height).color(Color::hex(0xffe0a0)).intensity(1.4).shadow(Shadow::None));
        }
        h.render();
        h.renderer.read_final()
    };

    let low = render_at_height(&mut h, 4.0);
    let high = render_at_height(&mut h, 48.0);

    // Find brightest x along the middle row (y = 32) on the glossy dome (x in 20..=40).
    let peak_x = |img: &(u32, u32, Vec<u8>)| (20..=40u32).max_by_key(|&x| luma(px(img, x, 32))).unwrap();
    let x_low = peak_x(&low);
    let x_high = peak_x(&high);
    // Low light hits the steeper left flank of the dome; high light moves the glint toward the dome's center (x = 30).
    assert!(x_high > x_low, "higher light shifts specular toward center: low={x_low}, high={x_high}");

    // Specular glint lift makes the dark glossy dome dramatically brighter than the identical matte dome.
    let glossy_peak = luma(px(&low, x_low, 32));
    let matte_peak = (56..=76u32).map(|x| luma(px(&low, x, 32))).max().unwrap();
    assert!(glossy_peak > matte_peak + 140, "dark metal glint ({glossy_peak}) should far exceed matte ({matte_peak})");
}

#[test]
fn wet_ground_glints_under_torchlight_and_respects_wet_gloss_setting() {
    let mut h = renderer();
    h.renderer.settings.specular_strength = 1.6;
    h.renderer.settings.specular_shininess = 18.0;
    h.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 44).then_some(([40, 38, 42, 255], Material::Rock)));
    h.renderer.weather_look.rain.detail = 0.4; // darken + wet gloss without mirror distraction
    h.renderer.apply_weather(&mut h.world, Some(&Readings { cover: 0.0, wetness: 1.0, ..Default::default() }), 0);

    let shot = |h: &mut Headless, wet_gloss: f32| {
        h.renderer.settings.wet_gloss = wet_gloss;
        {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            f.light(Light::point(Vec2::new(48.0, 38.0), 40.0).height(8.0).color(Color::hex(0xffd080)).intensity(1.5).shadow(Shadow::None));
        }
        h.render();
        h.renderer.read_final()
    };

    let no_glint = shot(&mut h, 0.0);
    let with_glint = shot(&mut h, 0.85);
    let sum_band = |img: &(u32, u32, Vec<u8>)| (44..48u32).flat_map(|y| (42..55u32).map(move |x| luma(px(img, x, y)))).sum::<u32>();
    assert!(sum_band(&with_glint) > sum_band(&no_glint) + 600, "wet ground glint: {} vs {}", sum_band(&with_glint), sum_band(&no_glint));
}

#[test]
fn rim_strength_lights_grazing_silhouette_edges_and_custom_material_sets_gloss() {
    let mut h = renderer();
    let dome = dome_sprite(&mut h, 10, [140, 140, 150], 0);
    let mat_wgsl = "
        fn material(in: MaterialIn) -> MaterialOut {
            var out = standard(in);
            out.gloss = 0.9;
            return out;
        }
    ";
    let mat_id = h.renderer.material_wgsl("glossy_mat.wgsl", mat_wgsl).unwrap();
    let flat_px = [40u8, 40, 45, 255].repeat(10 * 10);
    let flat = h.renderer.add_sprite(10, 10, &flat_px, None, (5, 5)).unwrap();

    let shot = |h: &mut Headless, rim: f32| {
        h.renderer.settings.rim_strength = rim;
        {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            f.sprite(dome, Vec2::new(28.0, 32.0)).layer(10);
            f.sprite(flat, Vec2::new(68.0, 32.0)).layer(10).material(mat_id);
            f.light(Light::point(Vec2::new(6.0, 32.0), 120.0).height(4.0).color(Color::hex(0x90d0ff)).intensity(0.55).shadow(Shadow::None));
        }
        h.render();
        (h.renderer.read_final(), h.renderer.read_buffer(BufferView::Gloss))
    };

    let (off_img, gloss_buf) = shot(&mut h, 0.0);
    let (on_img, _) = shot(&mut h, 2.5);

    // Grazing left edge of dome (x = 18) brightens substantially with rim_strength, while flat center (x = 28) is unchanged.
    let on_edge = luma(px(&on_img, 18, 32));
    let off_edge = luma(px(&off_img, 18, 32));
    assert!(on_edge > off_edge + 40, "rim lights grazing edge: on={on_edge} off={off_edge}");
    assert_eq!(px(&on_img, 28, 32), px(&off_img, 28, 32), "rim leaves flat center untouched");

    // Custom material wrote gloss = 0.9 -> ~230 in BufferView::Gloss.
    assert!((px(&gloss_buf, 68, 32)[0] as i32 - 230).abs() <= 3, "MaterialOut.gloss: {:?}", px(&gloss_buf, 68, 32));
}
