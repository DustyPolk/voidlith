//! Automatic normal generation (`Normals::Bevel`, `Normals::FromHeight`), painted normal
//! override precedence, Tiled `normals` property + hot reload, and rotated sprite normals
//! (SPEC.md section 17.2).

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::assets::{Assets, LoadOpts, Normals, load_png, load_png_with};
use voidlith::gfx::BufferView;
use std::path::{Path, PathBuf};

fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(rgba).unwrap();
    }
    out
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("auto_normals").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn touch(path: &Path, seconds_ahead: u64) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds_ahead);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 128, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.05, 0.05, 0.05);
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

#[test]
fn bevel_png_lights_facing_edge_brighter_and_writes_outward_normals() {
    let dir = scratch("bevel_png");
    let path = dir.join("block.png");
    let rgba = [160u8, 160, 160, 255].repeat(16 * 16);
    std::fs::write(&path, encode_png(16, 16, &rgba)).unwrap();

    let mut h = renderer();
    let beveled = load_png_with(&mut h.renderer, &path, LoadOpts::new(Pivot::TopLeft).normals(Normals::Bevel(4))).unwrap();
    let flat = load_png(&mut h.renderer, &path, Pivot::TopLeft).unwrap();

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.sprite(beveled, Vec2::new(20.0, 24.0)).layer(10);
        f.sprite(flat, Vec2::new(56.0, 24.0)).layer(10);
        // Light far to the left so left edges face it and right edges face away.
        f.light(Light::point(Vec2::new(-20.0, 32.0), 300.0).intensity(1.2).shadow(Shadow::None));
    }
    h.render();

    let normals = h.renderer.read_buffer(BufferView::Normal);
    let final_img = h.renderer.read_final();

    // Beveled block: left edge normal points left (r < 90), right edge points right (r > 165), center is flat (~128).
    assert!(px(&normals, 20, 32)[0] < 90, "left edge normal: {:?}", px(&normals, 20, 32));
    assert!(px(&normals, 35, 32)[0] > 165, "right edge normal: {:?}", px(&normals, 35, 32));
    assert!((px(&normals, 28, 32)[0] as i32 - 128).abs() <= 1, "center normal: {:?}", px(&normals, 28, 32));

    // Lit from the left: left edge of beveled sprite is significantly brighter than its right edge.
    let left_lit = luma(px(&final_img, 20, 32));
    let right_lit = luma(px(&final_img, 35, 32));
    assert!(left_lit > right_lit + 120, "beveled left ({left_lit}) should beat right ({right_lit})");

    // Flat sprite has nearly even left/right brightness.
    let flat_l = luma(px(&final_img, 56, 32));
    let flat_r = luma(px(&final_img, 71, 32));
    assert!(flat_l < flat_r + 80, "flat sprite stays even: {flat_l} vs {flat_r}");
}

#[test]
fn from_height_and_painted_normal_override_work_and_hot_reload() {
    let dir = scratch("height_override");
    let img_path = dir.join("slab.png");
    let rgba = [170u8, 170, 170, 255].repeat(16 * 16);
    std::fs::write(&img_path, encode_png(16, 16, &rgba)).unwrap();

    // Horizontal height ramp rising left->right (normals lean left: r < 128).
    let mut h_px = vec![0u8; 16 * 16 * 4];
    for y in 0..16u32 {
        for x in 0..16u32 {
            let v = (x * 17).min(255) as u8;
            let i = ((y * 16 + x) * 4) as usize;
            h_px[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    std::fs::write(dir.join("slab_h.png"), encode_png(16, 16, &h_px)).unwrap();

    // Hand-painted `_n.png` overrides only the center 4x4 patch to point hard right (240, 128).
    let mut n_px = vec![0u8; 16 * 16 * 4];
    for y in 6..10u32 {
        for x in 6..10u32 {
            let i = ((y * 16 + x) * 4) as usize;
            n_px[i..i + 4].copy_from_slice(&[240, 128, 255, 255]);
        }
    }
    std::fs::write(dir.join("slab_n.png"), encode_png(16, 16, &n_px)).unwrap();

    let mut h = renderer();
    let mut assets = Assets::default();
    let spr = assets.load_png_with(&mut h.renderer, &img_path, LoadOpts::new(Pivot::TopLeft).normals(Normals::FromHeight { strength: 2.0 })).unwrap();

    let draw_normals = |h: &mut Headless| {
        {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            f.sprite(spr, Vec2::new(20.0, 24.0)).layer(10);
        }
        h.render();
        h.renderer.read_buffer(BufferView::Normal)
    };

    let n1 = draw_normals(&mut h);
    assert!(px(&n1, 23, 32)[0] < 100, "height ramp leans left outside patch: {:?}", px(&n1, 23, 32));
    assert!((px(&n1, 28, 32)[0] as i32 - 240).abs() <= 2, "painted _n.png wins at center: {:?}", px(&n1, 28, 32));

    // Flip height ramp direction on disk and hot-reload via `Assets::reload_changed`.
    for y in 0..16u32 {
        for x in 0..16u32 {
            let v = ((15 - x) * 17).min(255) as u8;
            let i = ((y * 16 + x) * 4) as usize;
            h_px[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    let h_path = dir.join("slab_h.png");
    std::fs::write(&h_path, encode_png(16, 16, &h_px)).unwrap();
    touch(&h_path, 2);
    assert!(assets.reload_changed(&mut h.renderer, &mut h.world) >= 1, "reloaded _h.png");

    let n2 = draw_normals(&mut h);
    assert!(px(&n2, 23, 32)[0] > 155, "reloaded reversed ramp leans right: {:?}", px(&n2, 23, 32));
    assert!((px(&n2, 28, 32)[0] as i32 - 240).abs() <= 2, "painted _n.png still wins after reload: {:?}", px(&n2, 28, 32));
}

#[test]
fn tiled_normals_property_bevels_tiles_and_hot_reloads() {
    let dir = scratch("tiled_normals");
    // 2 tiles side by side (16x16 each): tile 0 uses tileset `bevel:3`, tile 1 overrides to `flat`.
    let rgba = [160u8, 160, 160, 255].repeat(32 * 16);
    std::fs::write(dir.join("tiles.png"), encode_png(32, 16, &rgba)).unwrap();
    let tsj = r#"{
        "columns": 2, "image": "tiles.png", "imagewidth": 32, "imageheight": 16,
        "margin": 0, "name": "tiles", "spacing": 0, "tilecount": 2, "tileheight": 16, "tilewidth": 16,
        "properties": [{ "name": "normals", "type": "string", "value": "bevel:3" }],
        "tiles": [{ "id": 1, "properties": [{ "name": "normals", "type": "string", "value": "flat" }] }]
    }"#;
    std::fs::write(dir.join("tiles.tsj"), tsj).unwrap();
    let tmj = r#"{
        "width": 2, "height": 1, "tilewidth": 16, "tileheight": 16, "orientation": "orthogonal",
        "tilesets": [{ "firstgid": 1, "source": "tiles.tsj" }],
        "layers": [{ "type": "tilelayer", "name": "ground", "width": 2, "height": 1, "data": [1, 2], "visible": true, "opacity": 1 }]
    }"#;
    let map_path = dir.join("map.tmj");
    std::fs::write(&map_path, tmj).unwrap();

    let mut h = renderer();
    let mut assets = Assets::default();
    assets.load_tiled(&mut h.renderer, &mut h.world, &map_path, Vec2::ZERO, 10).unwrap();

    let read_n = |h: &mut Headless| {
        {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
        }
        h.render();
        h.renderer.read_buffer(BufferView::Normal)
    };

    let n = read_n(&mut h);
    // Tile 0 (x 0..15): left edge tilts left (< 90), right edge tilts right (> 165).
    assert!(px(&n, 0, 8)[0] < 90, "tile 0 beveled left edge: {:?}", px(&n, 0, 8));
    assert!(px(&n, 15, 8)[0] > 165, "tile 0 beveled right edge: {:?}", px(&n, 15, 8));
    // Tile 1 (x 16..31): overridden to `flat` (128, 128).
    assert!((px(&n, 16, 8)[0] as i32 - 128).abs() <= 1, "tile 1 flat override: {:?}", px(&n, 16, 8));

    // Add a painted `_n.png` overriding tile 0's left edge to point right (230, 128), then hot-reload.
    let mut n_px = vec![0u8; 32 * 16 * 4];
    for y in 0..16u32 {
        for x in 0..4u32 {
            let i = ((y * 32 + x) * 4) as usize;
            n_px[i..i + 4].copy_from_slice(&[230, 128, 255, 255]);
        }
    }
    let n_path = dir.join("tiles_n.png");
    std::fs::write(&n_path, encode_png(32, 16, &n_px)).unwrap();
    touch(&n_path, 2);
    assert!(assets.reload_changed(&mut h.renderer, &mut h.world) >= 1, "tiled map reloaded new tiles_n.png");

    let n_after = read_n(&mut h);
    assert!((px(&n_after, 0, 8)[0] as i32 - 230).abs() <= 2, "painted tiles_n.png overrides bevel: {:?}", px(&n_after, 0, 8));
    assert!(px(&n_after, 15, 8)[0] > 165, "unpainted right edge keeps bevel: {:?}", px(&n_after, 15, 8));
}

#[test]
fn rotated_and_scaled_sprite_turns_normal_without_skew() {
    let mut h = renderer();
    let px_data = [200u8, 200, 200, 255].repeat(8 * 8);
    // Right-pointing normal: (228, 128) -> nx = +0.788, ny = 0.
    let aux_data = [228u8, 128, 0, 0].repeat(8 * 8);
    let s = h.renderer.add_sprite(8, 8, &px_data, Some(&aux_data), (4, 4)).unwrap();

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        // Unrotated at (20, 32)
        f.sprite(s, Vec2::new(20.0, 32.0)).layer(10);
        // Rotated +90 deg clockwise (x -> +y in y-down screen coords) at (48, 32)
        f.sprite(s, Vec2::new(48.0, 32.0)).layer(10).rotate(std::f32::consts::FRAC_PI_2);
        // Non-uniformly scaled (2x wide, 0.5x tall) and rotated +90 deg at (76, 32)
        f.sprite(s, Vec2::new(76.0, 32.0)).layer(10).scale(2.0, 0.5).rotate(std::f32::consts::FRAC_PI_2);
    }
    h.render();

    let n = h.renderer.read_buffer(BufferView::Normal);
    let unrot = px(&n, 20, 32);
    let rot90 = px(&n, 48, 32);
    let scaled_rot = px(&n, 76, 32);

    assert!((unrot[0] as i32 - 228).abs() <= 2 && (unrot[1] as i32 - 128).abs() <= 2, "unrotated: {unrot:?}");
    assert!((rot90[0] as i32 - 128).abs() <= 2 && (rot90[1] as i32 - 228).abs() <= 2, "rot90 should point down: {rot90:?}");
    assert!((scaled_rot[0] as i32 - 128).abs() <= 2 && (scaled_rot[1] as i32 - 228).abs() <= 2, "scaled+rot90 preserves unit normal length: {scaled_rot:?}");
}
