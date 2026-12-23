//! Outlines (SPEC.md section 8.4): a 1 px outline in one colour, outside
//! a sprite's opaque pixels (the quad grows by a pixel) or on its own edge pixels, with
//! flips, sway and aux data.

mod common;

use common::assert_golden;
use voidlith::headless::Headless;
use voidlith::prelude::*;
use std::collections::HashSet;

const W: u32 = 48;
const H: u32 = 24;

/// An arrow pointing right, with a notch, so a flip shows.
const ARROW: [&str; 7] = ["...W....", "...WW...", "WWWWWW..", "WWWWWWW.", "WWWWWW..", "...WW...", "...W...."];

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings = Settings::pixel_art();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

/// The final image with the arrow drawn at (16, 8), flipped, with `outline` applied.
fn draw(outline: Option<(bool, Color)>, flip: bool, wind: f32, aux: bool) -> (u32, u32, Vec<u8>) {
    let mut h = renderer();
    let arrow = if aux {
        // A normal map that leans right, so the aux atlas is in use.
        let rgba: Vec<u8> = ARROW.iter().flat_map(|r| r.chars().flat_map(|c| if c == 'W' { [255, 255, 255, 255] } else { [0; 4] })).collect();
        let normals: Vec<u8> = ARROW.iter().flat_map(|r| r.chars().flat_map(|_| [200, 128, 0, 0])).collect();
        h.renderer.add_sprite(8, 7, &rgba, Some(&normals), (0, 0)).unwrap()
    } else {
        h.renderer.sprite_from_rows(&ARROW, &[('W', 0xffffff)], (0, 0))
    };
    h.renderer.settings.wind = Vec2::new(wind, 0.0);
    h.renderer.settings.gust = 0.0;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    let mut s = f.sprite(arrow, Vec2::new(16.0, 8.0)).flip_x(flip).unlit();
    if wind != 0.0 {
        s = s.sway(3.0);
    }
    match outline {
        Some((true, c)) => {
            s.outline(c);
        }
        Some((false, c)) => {
            s.outline_inner(c);
        }
        None => {}
    }
    h.render();
    h.renderer.read_final()
}

/// The pixels of one colour, by position.
fn pixels_of(img: &(u32, u32, Vec<u8>), rgb: [u8; 3]) -> HashSet<(i32, i32)> {
    let (w, h, px) = img;
    (0..*h).flat_map(|y| (0..*w).map(move |x| (x, y))).filter(|&(x, y)| px[((y * w + x) * 4) as usize..][..3] == rgb).map(|(x, y)| (x as i32, y as i32)).collect()
}

fn neighbours((x, y): (i32, i32)) -> [(i32, i32); 4] {
    [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]
}

const RED: u32 = 0xff0000;
const WHITE: [u8; 3] = [255, 255, 255];

/// The outer outline of a shape: every clear pixel beside it.
fn outer(shape: &HashSet<(i32, i32)>) -> HashSet<(i32, i32)> {
    shape.iter().flat_map(|&p| neighbours(p)).filter(|p| !shape.contains(p)).collect()
}

/// The inner outline: every pixel of the shape beside a clear one.
fn inner(shape: &HashSet<(i32, i32)>) -> HashSet<(i32, i32)> {
    shape.iter().copied().filter(|&p| neighbours(p).iter().any(|n| !shape.contains(n))).collect()
}

#[test]
fn golden_inner_and_outer_outlines_on_a_flipped_sprite() {
    let shots = [draw(None, true, 0.0, false), draw(Some((true, Color::hex(RED))), true, 0.0, false), draw(Some((false, Color::hex(0xffd040))), true, 0.0, false), draw(Some((true, Color::hex(0x40a0ff))), false, 1.0, false)];
    let total = shots.len() as u32 * (W + 1) - 1;
    let mut img = vec![0u8; (total * H * 4) as usize];
    for (k, (w, h, px)) in shots.iter().enumerate() {
        for y in 0..*h {
            for x in 0..*w {
                let (s, d) = (((y * w + x) * 4) as usize, ((y * total + k as u32 * (W + 1) + x) * 4) as usize);
                img[d..d + 4].copy_from_slice(&px[s..s + 4]);
            }
        }
    }
    assert_golden("tests/golden/outline.png", total, H, &img);
}

#[test]
fn an_outer_outline_is_every_clear_pixel_beside_the_sprite_flipped_or_not() {
    for flip in [false, true] {
        let shape = pixels_of(&draw(None, flip, 0.0, false), WHITE);
        assert_eq!(shape.len(), 25, "the arrow's pixels: 1 + 2 + 6 + 7 + 6 + 2 + 1");
        let lined = draw(Some((true, Color::hex(RED))), flip, 0.0, false);
        assert_eq!(pixels_of(&lined, WHITE), shape, "the sprite itself is unchanged");
        assert_eq!(pixels_of(&lined, [255, 0, 0]), outer(&shape), "flip {flip}: the outline is the sprite's border, outside it");
    }
}

#[test]
fn an_inner_outline_is_the_sprites_own_edge() {
    for flip in [false, true] {
        let shape = pixels_of(&draw(None, flip, 0.0, false), WHITE);
        let lined = draw(Some((false, Color::hex(RED))), flip, 0.0, false);
        let edge = pixels_of(&lined, [255, 0, 0]);
        assert_eq!(edge, inner(&shape), "flip {flip}: the edge pixels");
        assert_eq!(pixels_of(&lined, WHITE), shape.difference(&edge).copied().collect(), "and the rest of the sprite as it was");
    }
}

#[test]
fn an_outline_follows_sway_and_a_sprite_with_aux_data() {
    // In a wind the rows of a swaying sprite shift; its outline is round the shifted shape.
    let shape = pixels_of(&draw(None, true, 1.0, false), WHITE);
    let straight = pixels_of(&draw(None, true, 0.0, false), WHITE);
    assert_ne!(shape, straight, "the wind moves the rows");
    let lined = draw(Some((true, Color::hex(RED))), true, 1.0, false);
    assert_eq!(pixels_of(&lined, [255, 0, 0]), outer(&shape));
    // With a normal map in the aux atlas the outline is the same, and the outline's own
    // pixels, which have no texel, take no aux data.
    let shape = pixels_of(&draw(None, true, 0.0, true), WHITE);
    assert_eq!(shape, straight);
    let lined = draw(Some((true, Color::hex(RED))), true, 0.0, true);
    assert_eq!(pixels_of(&lined, [255, 0, 0]), outer(&shape));
}
