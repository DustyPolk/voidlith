//! Animated tiles (SPEC.md section 8.8): Tiled's tile animations, read
//! from a tileset's JSON into a small table the graphics card looks up by tile and game
//! time; the frame shown brings its own glow and solidity.

mod common;

use common::assert_golden;
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::tiled::load_tiled;
use std::path::PathBuf;

const W: u32 = 64;
const H: u32 = 24;

/// Six 8 by 8 tiles in a row: two frames of water, with a light wave on row 1 or row 5 (the
/// second glows); rock; and a spike and its empty slot, for a trap that is solid half the time.
fn tileset_image() -> Vec<u8> {
    let mut px = vec![0u8; 48 * 8 * 4];
    for y in 0..8 {
        for x in 0..48 {
            let (tile, tx) = (x / 8, x % 8);
            let c: [u8; 4] = match tile {
                0 | 1 if y == if tile == 0 { 1 } else { 5 } => [180, 220, 255, 255],
                0 | 1 => [40, 100, 200, 255],
                2 => [110, 100, 90, 255],
                3 if tx >= 3 && tx <= 4 || y >= 6 => [200, 200, 210, 255],
                _ => [0, 0, 0, 0],
            };
            px[((y * 48 + x) * 4) as usize..][..4].copy_from_slice(&c);
        }
    }
    px
}

/// Writes the tileset and a map of 8 by 3 tiles: water along the bottom row, a rock and the
/// trap in the middle row. Returns the map's path.
fn write_map(test: &str) -> PathBuf {
    // A folder for each test: they run at once.
    let dir = PathBuf::from("target/test_tile_animation").join(test);
    std::fs::create_dir_all(&dir).unwrap();
    save_png(dir.join("water.png"), 48, 8, &tileset_image()).unwrap();
    let solid = serde_json::json!([{ "name": "solid", "type": "bool", "value": true }]);
    let set = serde_json::json!({
        "image": "water.png", "imagewidth": 48, "imageheight": 8, "tilewidth": 8, "tileheight": 8,
        "tilecount": 6, "columns": 6, "margin": 0, "spacing": 0,
        "tiles": [
            { "id": 0, "animation": [{ "tileid": 0, "duration": 200 }, { "tileid": 1, "duration": 200 }] },
            { "id": 1, "properties": [{ "name": "emissive", "type": "float", "value": 1.0 }] },
            { "id": 2, "properties": solid },
            { "id": 3, "properties": solid },
            { "id": 4, "animation": [{ "tileid": 3, "duration": 500 }, { "tileid": 4, "duration": 500 }] },
        ],
    });
    std::fs::write(dir.join("water.tsj"), set.to_string()).unwrap();
    let mut data = vec![0u32; 24];
    data[8 + 2] = 3; // rock
    data[8 + 5] = 5; // the trap (tile 4, animated)
    for x in 0..8 {
        data[16 + x] = 1; // water (tile 0, animated)
    }
    let map = serde_json::json!({
        "width": 8, "height": 3, "tilewidth": 8, "tileheight": 8,
        "tilesets": [{ "firstgid": 1, "source": "water.tsj" }],
        "layers": [{ "type": "tilelayer", "name": "ground", "width": 8, "height": 3, "data": data }],
    });
    std::fs::write(dir.join("pond.tmj"), map.to_string()).unwrap();
    dir.join("pond.tmj")
}

fn renderer(test: &str) -> (Headless, usize) {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    let index = load_tiled(&mut h.renderer, &mut h.world, write_map(test), Vec2::ZERO, 10).unwrap();
    (h, index)
}

/// The final image at `ms` of game time.
fn shot(h: &mut Headless, ms: u64) -> (u32, u32, Vec<u8>) {
    h.renderer.set_time(ms * 60 / 1000, 0.0, 60.0);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 12.0));
    drop(f);
    h.render();
    h.renderer.read_final()
}

fn at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

#[test]
fn a_tileset_with_animations_loads_from_tileds_json() {
    let (h, index) = renderer("loads");
    assert_eq!(h.world.tilemaps[index].animation_count(), 2, "the water and the trap");
}

#[test]
fn golden_an_animated_water_tile_at_two_times() {
    let (mut h, _) = renderer("golden");
    let (a, b) = (shot(&mut h, 0), shot(&mut h, 250));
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
    std::fs::create_dir_all("target/shots/59a").unwrap();
    save_png("target/shots/59a/water_two_times.png", total, H, &img).unwrap();
    assert_golden("tests/golden/tile_animation.png", total, H, &img);
}

#[test]
fn the_frame_follows_game_time_and_loops() {
    let (mut h, _) = renderer("loops");
    // The water's wave: on row 1 of the tile in the first 200 ms, row 5 in the next 200.
    let wave_row = |img: &(u32, u32, Vec<u8>)| (0..8).find(|&y| at(img, 20, 16 + y)[0] > 150);
    assert_eq!(wave_row(&shot(&mut h, 0)), Some(1));
    assert_eq!(wave_row(&shot(&mut h, 199)), Some(1));
    assert_eq!(wave_row(&shot(&mut h, 200)), Some(5));
    assert_eq!(wave_row(&shot(&mut h, 450)), Some(1), "round again after 400 ms");
}

#[test]
fn glow_and_solidity_follow_the_frame_shown() {
    let (mut h, index) = renderer("glow");
    // The second water frame glows: the material buffer's red is its glow.
    let glow = |h: &mut Headless, ms: u64| {
        shot(h, ms);
        let (w, _, m) = h.renderer.read_buffer(BufferView::Material);
        m[((20 * w + 20) * 4) as usize]
    };
    assert_eq!(glow(&mut h, 0), 0);
    assert!(glow(&mut h, 250) > 200);
    // The trap is solid while it shows the spike, for collision and for light.
    assert!(h.world.tilemaps[index].solid_at(2, 1), "the rock always");
    h.world.set_tile_clock(100);
    assert!(h.world.tilemaps[index].solid_at(5, 1), "the spike's frame");
    h.world.set_tile_clock(600);
    assert!(!h.world.tilemaps[index].solid_at(5, 1), "its empty frame");
    assert!(!h.world.tilemaps[index].solid_at(3, 2) && !h.world.tilemaps[index].solid_at(3, 0), "water and air never");
    h.world.set_tile_clock(100);
    assert!(h.world.solid_point(Vec2::new(44.0, 12.0)));
    h.world.set_tile_clock(1600);
    assert!(!h.world.solid_point(Vec2::new(44.0, 12.0)), "at 1,600 ms it is in its empty frame again");
}
