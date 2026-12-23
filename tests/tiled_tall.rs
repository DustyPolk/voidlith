//! Tile pictures larger than the map's cell, in tile layers, drawn as Tiled draws them (SPEC.md
//! section 8.8). The maps and Tiled's own pictures of them, from
//! `tmxrasterizer`, are made by `tests/assets/tiled/tall/make.mjs`.

use voidlith::assets::decode_png;
use voidlith::world::tilemap::{FLIP_H, encode_cell};
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::tiled::load_tiled;
use std::path::Path;

const DIR: &str = "tests/assets/tiled/tall";

type Image = (u32, u32, Vec<u8>);

/// A renderer whose final image shows a tile's colours as they are: no light but a white
/// ambient, a black sky, no palette.
fn renderer(view: (u32, u32)) -> Headless {
    let mut h = Headless::new(GfxConfig { virtual_size: view, guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() }, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.settings.ambient = Color::WHITE;
    h
}

/// The final image with its top-left corner at world point `at`, at `ms` of game time.
fn shot(h: &mut Headless, at: Vec2, ms: u64) -> Image {
    let (w, hgt) = h.renderer.cfg.virtual_size;
    let size = Vec2::new(w as f32, hgt as f32);
    h.renderer.set_time(ms * 60 / 1000, 0.0, 60.0);
    h.renderer.begin_frame().camera(at + size * 0.5);
    h.render();
    h.renderer.read_final()
}

fn load_png(path: &str) -> Image {
    decode_png(Path::new(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Saves an image, and a copy 8 times as large, under `target/shots/73b2`.
fn save(name: &str, img: &Image) {
    std::fs::create_dir_all("target/shots/73b2").unwrap();
    save_png(format!("target/shots/73b2/{name}.png"), img.0, img.1, &img.2).unwrap();
    let big: Vec<u8> = (0..img.1 * 8).flat_map(|y| (0..img.0 * 8).flat_map(move |x| img.2[(((y / 8) * img.0 + x / 8) * 4) as usize..][..4].to_vec())).collect();
    save_png(format!("target/shots/73b2/{name}_x8.png"), img.0 * 8, img.1 * 8, &big).unwrap();
}

/// Compares the engine's picture with the window at `at` of Tiled's: every pixel Tiled
/// leaves clear is the engine's black sky, and every other has Tiled's colour. Panics with
/// the pixels that differ.
fn matches_tiled(name: &str, ours: &Image, tiled: &Image, at: (u32, u32)) {
    save(name, ours);
    let mut want = vec![0u8; ours.2.len()];
    let mut wrong = Vec::new();
    for y in 0..ours.1 {
        for x in 0..ours.0 {
            let t = &tiled.2[(((at.1 + y) * tiled.0 + at.0 + x) * 4) as usize..][..4];
            let w = if t[3] == 0 { [0, 0, 0] } else { [t[0], t[1], t[2]] };
            let i = ((y * ours.0 + x) * 4) as usize;
            want[i..i + 4].copy_from_slice(&[w[0], w[1], w[2], 255]);
            if ours.2[i..i + 3] != w {
                wrong.push((x, y, [ours.2[i], ours.2[i + 1], ours.2[i + 2]], w));
            }
        }
    }
    save(&format!("{name}_tiled"), &(ours.0, ours.1, want));
    assert!(wrong.is_empty(), "{name}: {} pixels differ from Tiled's picture, the first (x, y, ours, Tiled's): {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
}

#[test]
fn tall_wide_flipped_and_overlapping_tiles_match_tiled() {
    let tiled = load_png(&format!("{DIR}/tall.png"));
    let mut h = renderer((tiled.0, tiled.1));
    let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("tall.tmx"), Vec2::ZERO, 10).unwrap();
    let img = shot(&mut h, Vec2::ZERO, 0);
    matches_tiled("tall", &img, &tiled, (0, 0));
    // The ground's tiles fit their cells; the things' tallest picture, the tower on its end,
    // is three cells high and its side two wide, and turned it is three wide.
    let map = &h.world.tilemaps[index];
    assert_eq!((map.layers[0].reach(), map.layers[1].reach()), ((0, 0), (2, 2)));
}

#[test]
fn where_four_chunks_meet_matches_tiled() {
    let tiled = load_png(&format!("{DIR}/border.png"));
    let mut h = renderer((112, 96));
    let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("border.tmx"), Vec2::ZERO, 10).unwrap();
    let img = shot(&mut h, Vec2::new(1984.0, 1984.0), 0);
    matches_tiled("border", &img, &tiled, (1984, 1984));
    let things = &h.world.tilemaps[index].layers[1];
    assert_eq!((things.chunks(), things.chunks_drawn()), (4, 4), "the things lie in four chunks, and all four are drawn");
}

#[test]
fn a_set_cell_that_puts_a_tall_tile_at_a_chunk_border_draws_it_whole() {
    let tiled = load_png(&format!("{DIR}/border_edit.png"));
    let mut h = renderer((112, 96));
    let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("border.tmx"), Vec2::ZERO, 10).unwrap();
    let at = Vec2::new(1984.0, 1984.0);
    // Drawn once first, so that the chunks are on the graphics card and only the changed
    // cells go.
    shot(&mut h, at, 0);
    let map = &mut h.world.tilemaps[index];
    let tower = map.cell(1, 255, 256);
    let sprite = Sprite((tower & 0xffff) as u16 - 1);
    map.set_cell(1, 261, 256, encode_cell(Some(sprite), 0, false));
    map.set_cell(1, 255, 261, encode_cell(Some(sprite), FLIP_H, false));
    let img = shot(&mut h, at, 0);
    // Each cell goes to its own chunk's texture and to those its picture reaches into: the
    // first to the chunk above, the second to the chunk right of it. Only the rectangle of
    // changed cells goes, per chunk: here 1 + 1 + the 7 by 6 rectangle round two cells in
    // the bottom-right chunk, not a chunk's 65,536.
    assert_eq!(h.world.tilemaps[index].last_upload(), 44);
    matches_tiled("border_edit", &img, &tiled, (1984, 1984));
}

#[test]
fn an_animated_tall_tile_shows_each_frame_whole() {
    let tiled = load_png(&format!("{DIR}/tall.png"));
    let mut h = renderer((tiled.0, tiled.1));
    load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("tall.tmx"), Vec2::ZERO, 10).unwrap();
    let px = |img: &Image, x: u32, y: u32| -> [u8; 3] {
        let i = ((y * img.0 + x) * 4) as usize;
        [img.2[i], img.2[i + 1], img.2[i + 2]]
    };
    // The pine at cell (3, 3) is 16 pixels high, so its crown is in row 2, over the cell
    // above; after 500 ms it is the autumn oak, whose crown is there too. Both trunks are in
    // the pine's own cell.
    let (pine, autumn, trunk) = ([30, 110, 150], [210, 130, 40], [120, 72, 36]);
    let first = shot(&mut h, Vec2::ZERO, 0);
    let second = shot(&mut h, Vec2::ZERO, 600);
    save("pine_then_autumn", &second);
    assert_eq!((px(&first, 27, 18), px(&first, 27, 22), px(&first, 27, 28)), (pine, pine, trunk));
    assert_eq!((px(&second, 27, 18), px(&second, 27, 22), px(&second, 27, 28)), (autumn, autumn, trunk));
}

#[test]
fn a_layer_whose_tiles_fit_their_cells_reaches_nowhere() {
    let mut h = renderer((48, 32));
    let index = load_tiled(&mut h.renderer, &mut h.world, "tests/assets/tiled/map_csv.tmj", Vec2::ZERO, 10).unwrap();
    shot(&mut h, Vec2::ZERO, 0);
    let map = &h.world.tilemaps[index];
    assert!(map.layers.iter().all(|l| l.reach() == (0, 0)));
}
