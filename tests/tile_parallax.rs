//! Parallax and offsets for tile layers (SPEC.md section 8.8): Tiled's
//! `parallaxx`, `parallaxy`, `offsetx` and `offsety`, read from a map and applied, so a
//! background layer scrolls slower than the foreground; only layers without parallax
//! collide and cast shadows.

mod common;

use common::assert_golden;
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::tiled::load_tiled;
use std::path::PathBuf;

const W: u32 = 64;
const H: u32 = 32;

/// Three 8 by 8 tiles: a pale back block, a red front marker, and grey rock.
fn tiles() -> Vec<u8> {
    let mut px = vec![0u8; 24 * 8 * 4];
    for y in 0..8 {
        for x in 0..24 {
            let c: [u8; 4] = [[90, 110, 160, 255], [220, 60, 50, 255], [120, 110, 100, 255]][(x / 8) as usize];
            px[((y * 24 + x) * 4) as usize..][..4].copy_from_slice(&c);
        }
    }
    px
}

/// A map 32 tiles wide and 4 high: a back layer at half parallax with a block every 8
/// tiles (and solid, which it must not be for collision), a front layer with a marker every
/// 8 tiles, and a solid rock layer shifted 4 pixels right.
fn write_map(test: &str) -> PathBuf {
    let dir = PathBuf::from("target/test_tile_parallax").join(test);
    std::fs::create_dir_all(&dir).unwrap();
    save_png(dir.join("t.png"), 24, 8, &tiles()).unwrap();
    let (w, h) = (32usize, 4usize);
    let mut back = vec![0u32; w * h];
    let mut front = vec![0u32; w * h];
    let mut rock = vec![0u32; w * h];
    for x in (0..w).step_by(8) {
        back[w + x] = 1;
        front[2 * w + x + 2] = 2;
    }
    rock[3 * w + 20] = 3;
    let solid = serde_json::json!([{ "name": "solid", "type": "bool", "value": true }]);
    let set = serde_json::json!({ "firstgid": 1, "image": "t.png", "imagewidth": 24, "imageheight": 8, "tilewidth": 8, "tileheight": 8, "tilecount": 3, "columns": 3 });
    let map = serde_json::json!({
        "width": w, "height": h, "tilewidth": 8, "tileheight": 8, "tilesets": [set],
        "layers": [
            { "type": "tilelayer", "name": "back", "data": back, "parallaxx": 0.5, "parallaxy": 0.5, "properties": solid },
            { "type": "tilelayer", "name": "front", "data": front },
            { "type": "tilelayer", "name": "rock", "data": rock, "offsetx": 4, "offsety": 0, "properties": solid },
        ],
    });
    std::fs::write(dir.join("hills.tmj"), map.to_string()).unwrap();
    dir.join("hills.tmj")
}

fn renderer(test: &str) -> (Headless, usize) {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    let index = load_tiled(&mut h.renderer, &mut h.world, write_map(test), Vec2::ZERO, 10).unwrap();
    (h, index)
}

fn shot(h: &mut Headless, camera_x: f32) -> (u32, u32, Vec<u8>) {
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(camera_x, 16.0));
    drop(f);
    h.render();
    h.renderer.read_final()
}

/// The screen columns where row `y` shows colour `rgb`'s left edge.
fn edges(img: &(u32, u32, Vec<u8>), y: u32, rgb: [u8; 3]) -> Vec<u32> {
    let is = |x: u32| {
        let i = ((y * img.0 + x) * 4) as usize;
        img.2[i..i + 3] == rgb
    };
    (0..img.0).filter(|&x| is(x) && (x == 0 || !is(x - 1))).collect()
}

#[test]
fn a_maps_layer_parallax_and_offsets_load_from_the_tmj() {
    let (h, index) = renderer("loads");
    let layers = &h.world.tilemaps[index].layers;
    assert_eq!((layers[0].name.as_str(), layers[0].parallax, layers[0].offset), ("back", Vec2::splat(0.5), Vec2::ZERO));
    assert_eq!((layers[1].parallax, layers[1].offset), (Vec2::ONE, Vec2::ZERO));
    assert_eq!((layers[2].parallax, layers[2].offset), (Vec2::ONE, Vec2::new(4.0, 0.0)));
}

#[test]
fn golden_the_back_layer_moves_half_as_far_as_the_camera() {
    let (mut h, _) = renderer("golden");
    let (a, b) = (shot(&mut h, 48.0), shot(&mut h, 88.0));
    // The camera moved 40 pixels: the front markers 40 across the screen, the back blocks 20.
    let (back, front) = ([90, 110, 160], [220, 60, 50]);
    // Front markers stand at world x 16 + 64k; the view's left edge is the camera less 32,
    // so they are at view x 16 + 64k - (camera - 32): 0 for camera 48, 24 for camera 88.
    let (fa, fb) = (edges(&a, 20, front), edges(&b, 20, front));
    assert_eq!((fa, fb), (vec![0], vec![24]), "the front layer moves with the camera, 40 pixels");
    // Back blocks stand at world x 64k, row 1, at half parallax: the layer's scroll is half
    // the internal image's origin (camera - 40), rounded, so the block at x 64 is at view x
    // 52 for camera 48 and 32 for camera 88: 20 pixels, half as far.
    let (ba, bb) = (edges(&a, 8, back), edges(&b, 8, back));
    assert_eq!((ba, bb), (vec![52], vec![32]), "the back layer moves half as far");
    let total = W * 2 + 1;
    let mut img = vec![0u8; (total * H * 4) as usize];
    for (k, (w, _, px)) in [&a, &b].into_iter().enumerate() {
        for y in 0..H {
            for x in 0..*w {
                let (s, d) = (((y * w + x) * 4) as usize, ((y * total + k as u32 * (W + 1) + x) * 4) as usize);
                img[d..d + 4].copy_from_slice(&px[s..s + 4]);
            }
        }
    }
    std::fs::create_dir_all("target/shots/59b").unwrap();
    save_png("target/shots/59b/two_camera_positions.png", total, H, &img).unwrap();
    assert_golden("tests/golden/tile_parallax.png", total, H, &img);
}

#[test]
fn only_layers_without_parallax_collide_and_cast_shadows() {
    let (mut h, index) = renderer("solid");
    let map = &h.world.tilemaps[index];
    // The back layer's block at tile (0, 1) is marked solid, but it is scenery.
    assert!(!map.solid(Vec2::new(4.0, 12.0)) && !map.solid_at(0, 1));
    // The rock at tile (20, 3), shifted 4 pixels right, collides where it is drawn.
    assert!(map.solid(Vec2::new(164.0 + 3.0, 28.0)) && map.solid(Vec2::new(164.0 + 7.5, 28.0)));
    assert!(!map.solid(Vec2::new(162.0, 28.0)), "not where it would be without the offset");
    assert!(map.overlaps(Vec2::new(170.0, 25.0), Vec2::new(173.0, 30.0)));
    assert!(!map.overlaps(Vec2::new(158.0, 25.0), Vec2::new(163.0, 30.0)));
    // In the material buffer the back blocks are no occluder.
    shot(&mut h, 32.0);
    let (w, _, m) = h.renderer.read_buffer(BufferView::Material);
    let (fw, _, f) = h.renderer.read_final();
    let back_px = (0..32u32).flat_map(|y| (0..fw).map(move |x| (x, y))).find(|&(x, y)| f[((y * fw + x) * 4) as usize..][..3] == [90, 110, 160]).expect("a back block in view");
    assert_eq!(m[((back_px.1 * w + back_px.0) * 4 + 1) as usize], 0, "no occluder at {back_px:?}");
}
