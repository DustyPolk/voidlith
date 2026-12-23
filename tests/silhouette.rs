//! Silhouettes (SPEC.md section 8.4): where nearer pixels hide a sprite
//! that asks for it, its shape shows in one flat colour, from a second draw with the depth
//! test turned round. Sprites that do not ask are drawn once.

mod common;

use common::assert_golden;
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::BufferView;

const W: u32 = 64;
const H: u32 = 24;
const BRICK: u32 = 0x806040;
const GHOST: u32 = 0x60c0ff;

const FIGURE: [&str; 12] = [
    "..DDD...", ".DSSSD..", ".DSSSD..", "..DSD...", ".DTTTD..", "DTTTTTD.", "DSTTTSD.", ".DTTTD..", ".DPPPD..", ".DP.PD..", ".DP.PD..", ".DD.DD..",
];

struct Scene {
    h: Headless,
    figure: Sprite,
    wall: Sprite,
}

fn scene(lighting: bool) -> Scene {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.settings.lighting = lighting;
    h.renderer.settings.ambient = Color::linear(0.05, 0.05, 0.05);
    let figure = h.renderer.sprite_from_rows(&FIGURE, &[('D', 0x101018), ('S', 0xf0c090), ('T', 0x3a6bd0), ('P', 0x203060)], (0, 0));
    let rows: Vec<String> = (0..20).map(|y| (0..12).map(|x| if (x + (y / 4) * 3) % 6 == 0 || y % 4 == 0 { 'm' } else { 'b' }).collect()).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let wall = h.renderer.sprite_from_rows(&rows, &[('b', BRICK), ('m', 0x5a4030)], (0, 0));
    Scene { h, figure, wall }
}

/// The wall at x 16..28 on layer 10; the figure on layer 5 at x 12 (half behind the wall),
/// with a silhouette if `ghost`, and a second figure at x 40 behind its own wall at 40..52,
/// with no silhouette. Returns the image and how many silhouettes the frame drew.
fn draw(s: &mut Scene, ghost: bool) -> ((u32, u32, Vec<u8>), usize) {
    let mut f = s.h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    for x in [16.0, 40.0] {
        f.sprite(s.wall, Vec2::new(x, 2.0)).layer(10).casts_shadow();
    }
    let hero = f.sprite(s.figure, Vec2::new(12.0, 6.0)).layer(5).unlit();
    if ghost {
        hero.silhouette(Color::hex(GHOST));
    }
    f.sprite(s.figure, Vec2::new(44.0, 6.0)).layer(5).unlit();
    let count = f.silhouette_count();
    s.h.render();
    (s.h.renderer.read_final(), count)
}

fn at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> u32 {
    let i = ((y * img.0 + x) * 4) as usize;
    (img.2[i] as u32) << 16 | (img.2[i + 1] as u32) << 8 | img.2[i + 2] as u32
}

/// Whether the figure has a pixel at (x, y) of itself.
fn figure_at(x: i32, y: i32) -> bool {
    (0..8).contains(&x) && (0..12).contains(&y) && FIGURE[y as usize].as_bytes()[x as usize] != b'.'
}

#[test]
fn golden_the_heros_silhouette_through_a_wall() {
    let mut s = scene(false);
    let (img, count) = draw(&mut s, true);
    assert_eq!(count, 1);
    assert_golden("tests/golden/silhouette.png", img.0, img.1, &img.2);
}

#[test]
fn the_hidden_part_shows_in_the_silhouette_colour_and_nothing_else_changes() {
    let mut s = scene(false);
    let (plain, none) = draw(&mut s, false);
    let (ghost, one) = draw(&mut s, true);
    assert_eq!((none, one), (0, 1), "only the sprite that asks is drawn twice");
    for y in 0..H {
        for x in 0..W {
            let (fx, fy) = (x as i32 - 12, y as i32 - 6);
            let behind = (16..28).contains(&x) && (2..22).contains(&y);
            if behind && figure_at(fx, fy) {
                assert_eq!(at(&ghost, x, y), GHOST, "the hidden figure at {x},{y}");
            } else {
                assert_eq!(at(&ghost, x, y), at(&plain, x, y), "unchanged at {x},{y}");
            }
        }
    }
    // The second figure asked for nothing: behind its wall, only the wall's two colours show.
    for y in 6..18 {
        for x in 44..52 {
            assert!([BRICK, 0x5a4030].contains(&at(&ghost, x, y)), "only wall at {x},{y}");
        }
    }
}

#[test]
fn a_silhouette_is_unlit_and_the_wall_still_blocks_light() {
    let mut s = scene(true);
    let (img, _) = draw(&mut s, true);
    // In the dark, the wall is dark and the silhouette keeps its colour.
    let wall = at(&img, 27, 3);
    assert!(wall >> 16 < BRICK >> 16 && wall != GHOST, "the wall is in the dark: {wall:06x}");
    let ghost_px = (16..28).flat_map(|x| (2..22).map(move |y| (x, y))).filter(|&(x, y)| figure_at(x as i32 - 12, y as i32 - 6));
    for (x, y) in ghost_px {
        assert_eq!(at(&img, x, y), GHOST, "lit or not, the silhouette is its colour at {x},{y}");
    }
    // The material buffer there: the wall's occluder kept (green), light turned off (blue).
    let (mw, _, m) = s.h.renderer.read_buffer(BufferView::Material);
    let i = ((11 * mw + 18) * 4) as usize;
    assert!(figure_at(18 - 12, 11 - 6));
    assert_eq!((m[i + 1], m[i + 2]), (255, 0), "occluder kept, unlit, at 18,11");
}
