//! Palette swap (SPEC.md section 8.4): a sprite drawn through a swap set
//! shows each "from" colour as its "to" colour; a set changed shows on every sprite that
//! names it in the next frame.

mod common;

use common::assert_golden;
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::frame::{MAX_SWAP_SETS, SwapSet};

const W: u32 = 64;
const H: u32 = 20;

const SKIN: u32 = 0xf0c090;
const SHIRT: u32 = 0x3a6bd0;
const PANTS: u32 = 0x203060;
const DARK: u32 = 0x101018;

/// A small figure: head, shirt and legs, with a dark edge.
const FIGURE: [&str; 12] = [
    "..DDD...", ".DSSSD..", ".DSSSD..", "..DSD...", ".DTTTD..", "DTTTTTD.", "DSTTTSD.", ".DTTTD..", ".DPPPD..", ".DP.PD..", ".DP.PD..", ".DD.DD..",
];

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

fn figure(h: &mut Headless) -> Sprite {
    h.renderer.sprite_from_rows(&FIGURE, &[('D', DARK), ('S', SKIN), ('T', SHIRT), ('P', PANTS)], (0, 0))
}

/// Draws the figure at x = 4, 20, 36, 52 through these sets (`None` for no swap).
fn draw(h: &mut Headless, sprite: Sprite, sets: [Option<SwapSet>; 4]) -> (u32, u32, Vec<u8>) {
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    for (k, set) in sets.iter().enumerate() {
        let s = f.sprite(sprite, Vec2::new(4.0 + k as f32 * 16.0, 4.0)).unlit();
        if let Some(set) = set {
            s.swap(*set);
        }
    }
    h.render();
    h.renderer.read_final()
}

fn at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> u32 {
    let i = ((y * img.0 + x) * 4) as usize;
    (img.2[i] as u32) << 16 | (img.2[i + 1] as u32) << 8 | img.2[i + 2] as u32
}

#[test]
fn golden_one_sprite_in_three_swap_sets() {
    let mut h = renderer();
    let sprite = figure(&mut h);
    let red = h.renderer.add_swap_set(&[(SHIRT, 0xd03a3a), (PANTS, 0x602020)]).unwrap();
    let green = h.renderer.add_swap_set(&[(SHIRT, 0x3ad06b), (PANTS, 0x206030), (SKIN, 0xc08a60)]).unwrap();
    let ghost = h.renderer.add_swap_set(&[(SHIRT, 0xe0e0f0), (PANTS, 0xa0a0c0), (SKIN, 0xf0f0ff), (DARK, 0x6060a0)]).unwrap();
    let img = draw(&mut h, sprite, [None, Some(red), Some(green), Some(ghost)]);
    assert_golden("tests/golden/swap.png", img.0, img.1, &img.2);
}

#[test]
fn each_from_colour_shows_its_to_colour_and_the_rest_stay() {
    let mut h = renderer();
    let sprite = figure(&mut h);
    let red = h.renderer.add_swap_set(&[(SHIRT, 0xd03a3a), (PANTS, 0x602020)]).unwrap();
    let img = draw(&mut h, sprite, [None, Some(red), None, None]);
    // The shirt at (2, 4) of the figure, the legs at (2, 8), the skin at (2, 1), the edge at (2, 0).
    let (plain, swapped) = (4, 20);
    assert_eq!([at(&img, plain + 2, 4 + 4), at(&img, plain + 2, 4 + 8)], [SHIRT, PANTS], "no set, no swap");
    assert_eq!([at(&img, swapped + 2, 4 + 4), at(&img, swapped + 2, 4 + 8)], [0xd03a3a, 0x602020], "the pairs' colours");
    assert_eq!([at(&img, swapped + 2, 4 + 1), at(&img, swapped + 2, 4)], [SKIN, DARK], "a colour no pair names stays");
}

#[test]
fn a_changed_set_shows_on_every_sprite_that_names_it_in_the_next_frame() {
    let mut h = renderer();
    let sprite = figure(&mut h);
    let team = h.renderer.add_swap_set(&[(SHIRT, 0xd03a3a)]).unwrap();
    let other = h.renderer.add_swap_set(&[(SHIRT, 0x3ad06b)]).unwrap();
    let sets = [Some(team), Some(other), Some(team), None];
    let before = draw(&mut h, sprite, sets);
    assert_eq!([at(&before, 4 + 2, 8), at(&before, 20 + 2, 8), at(&before, 36 + 2, 8)], [0xd03a3a, 0x3ad06b, 0xd03a3a]);
    // The team changes colour: both of its sprites, and not the other.
    h.renderer.set_swap_set(team, &[(SHIRT, 0xd0b03a), (PANTS, 0x504010)]).unwrap();
    let after = draw(&mut h, sprite, sets);
    assert_eq!([at(&after, 4 + 2, 8), at(&after, 20 + 2, 8), at(&after, 36 + 2, 8)], [0xd0b03a, 0x3ad06b, 0xd0b03a]);
    assert_eq!([at(&after, 4 + 2, 12), at(&after, 36 + 2, 12), at(&after, 20 + 2, 12)], [0x504010, 0x504010, PANTS]);
}

#[test]
fn a_set_is_at_most_sixteen_pairs_and_there_are_at_most_256() {
    let mut h = renderer();
    let pairs: Vec<(u32, u32)> = (0..17).map(|i| (i, i + 1)).collect();
    assert!(h.renderer.add_swap_set(&pairs).unwrap_err().contains("at most 16"));
    for _ in 0..MAX_SWAP_SETS {
        h.renderer.add_swap_set(&pairs[..16]).unwrap();
    }
    assert!(h.renderer.add_swap_set(&[]).unwrap_err().contains("taken"));
}
