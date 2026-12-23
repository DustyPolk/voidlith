//! Wobble and transform (SPEC.md section 8.4): rows shifted by whole
//! pixels in a travelling wave, and a sprite turned and scaled about its pivot with each
//! screen pixel showing one texel, so no colour the sprite lacks appears (rule R1).

mod common;

use common::assert_golden;
use voidlith::headless::Headless;
use voidlith::prelude::*;
use std::collections::HashSet;

const W: u32 = 96;
const H: u32 = 40;

const FIGURE: [&str; 12] = [
    "..DDD...", ".DSSSD..", ".DSSSD..", "..DSD...", ".DTTTD..", "DTTTTTD.", "DSTTTSD.", ".DTTTD..", ".DPPPD..", ".DP.PD..", ".DP.PD..", ".DD.DD..",
];
const LEGEND: [(char, u32); 4] = [('D', 0x101018), ('S', 0xf0c090), ('T', 0x3a6bd0), ('P', 0x203060)];

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings = Settings::pixel_art();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

/// The figure's colour at a texel of it, or None where it is clear or outside.
fn texel(x: i32, y: i32) -> Option<u32> {
    if !(0..8).contains(&x) || !(0..12).contains(&y) {
        return None;
    }
    let c = FIGURE[y as usize].as_bytes()[x as usize] as char;
    LEGEND.iter().find(|l| l.0 == c).map(|l| l.1)
}

fn at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> u32 {
    let i = ((y * img.0 + x) * 4) as usize;
    (img.2[i] as u32) << 16 | (img.2[i + 1] as u32) << 8 | img.2[i + 2] as u32
}

/// Draws one frame at game time `tick / 60` with `draw` and returns the final image.
fn shot(h: &mut Headless, tick: u64, draw: impl FnOnce(&mut Frame)) -> (u32, u32, Vec<u8>) {
    h.renderer.set_time(tick, 0.0, 60.0);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    draw(&mut f);
    drop(f);
    h.render();
    h.renderer.read_final()
}

/// A wobbling figure at (10, 14) and the figure turned by 30 degrees and scaled by 2 about
/// its middle, at (64, 20).
fn scene(h: &mut Headless, tick: u64) -> (u32, u32, Vec<u8>) {
    let top_left = h.renderer.sprite_from_rows(&FIGURE, &LEGEND, (0, 0));
    let middle = h.renderer.sprite_from_rows(&FIGURE, &LEGEND, (4, 6));
    shot(h, tick, |f| {
        f.sprite(top_left, Vec2::new(10.0, 14.0)).unlit().wobble(2.0, 0.15, 1.0);
        f.sprite(middle, Vec2::new(64.0, 20.0)).unlit().rotate(30f32.to_radians()).scale(2.0, 2.0);
    })
}

#[test]
fn golden_a_wobble_at_two_times_and_a_turned_scaled_sprite() {
    let mut h = renderer();
    let a = scene(&mut h, 0);
    let b = scene(&mut h, 15);
    assert_ne!(a.2, b.2, "the wave travels");
    // The two shots side by side, a column apart.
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
    assert_golden("tests/golden/wobble_transform.png", total, H, &img);
}

#[test]
fn each_wobbling_row_is_the_row_shifted_by_whole_pixels() {
    let mut h = renderer();
    let mut shifts = HashSet::new();
    for tick in [0, 7, 15, 31] {
        let img = scene(&mut h, tick);
        for y in 0..12i32 {
            // The row as drawn, x 4..24 of the image, against the figure's row shifted by -2..=2.
            let drawn: Vec<Option<u32>> = (4..24).map(|x| Some(at(&img, x, 14 + y as u32)).filter(|&c| c != 0)).collect();
            let shift = (-2..=2).find(|&s| (4..24).all(|x| drawn[(x - 4) as usize] == texel(x as i32 - 10 - s, y)));
            let shift = shift.unwrap_or_else(|| panic!("tick {tick}: row {y} is not a whole-pixel shift of the figure's row"));
            shifts.insert(shift);
        }
    }
    assert!(shifts.len() >= 3, "the rows move by different amounts: {shifts:?}");
}

#[test]
fn a_turned_and_scaled_sprite_has_only_the_sprites_colours() {
    let mut h = renderer();
    let img = scene(&mut h, 0);
    let colours: HashSet<u32> = LEGEND.iter().map(|l| l.1).chain([0]).collect();
    let mut drawn = 0;
    for y in 0..H {
        for x in 40..W {
            let c = at(&img, x, y);
            assert!(colours.contains(&c), "{c:06x} at {x},{y} is not a colour of the sprite");
            drawn += (c != 0) as u32;
        }
    }
    // Scaled by 2, the figure covers about four times as many pixels as it has.
    let pixels = (0..12).flat_map(|y| (0..8).map(move |x| (x, y))).filter(|&(x, y)| texel(x, y).is_some()).count() as u32;
    assert!((pixels * 4 - 30..pixels * 4 + 30).contains(&drawn), "{drawn} pixels for {pixels} scaled by 2");
}

#[test]
fn a_quarter_turn_moves_every_pixel_exactly() {
    let mut h = renderer();
    let sprite = h.renderer.sprite_from_rows(&FIGURE, &LEGEND, (0, 0));
    for turns in 0..4 {
        let img = shot(&mut h, 0, |f| {
            f.sprite(sprite, Vec2::new(48.0, 20.0)).unlit().rot90(turns);
        });
        let mut drawn = 0;
        for y in 0..H as i32 {
            for x in 0..W as i32 {
                // Back from the screen to the sprite: the inverse of a turn clockwise.
                let (dx, dy) = (x - 48, y - 20);
                let (tx, ty) = match turns {
                    0 => (dx, dy),
                    1 => (dy, -dx - 1),
                    2 => (-dx - 1, -dy - 1),
                    _ => (-dy - 1, dx),
                };
                let want = texel(tx, ty).unwrap_or(0);
                assert_eq!(at(&img, x as u32, y as u32), want, "{turns} turns at {x},{y}");
                drawn += (want != 0) as u32;
            }
        }
        let pixels = (0..12).flat_map(|y| (0..8).map(move |x| (x, y))).filter(|&(x, y)| texel(x, y).is_some()).count();
        assert_eq!(drawn as usize, pixels, "every pixel kept");
    }
}

#[test]
fn transforms_multiply_and_an_outline_follows_the_turned_shape() {
    let mut h = renderer();
    let sprite = h.renderer.sprite_from_rows(&FIGURE, &LEGEND, (0, 0));
    let quarter = shot(&mut h, 0, |f| {
        f.sprite(sprite, Vec2::new(48.0, 20.0)).unlit().rot90(1);
    });
    let halves = shot(&mut h, 0, |f| {
        f.sprite(sprite, Vec2::new(48.0, 20.0)).unlit().rotate(std::f32::consts::FRAC_PI_4).rotate(std::f32::consts::FRAC_PI_4);
    });
    assert_eq!(quarter.2, halves.2, "two eighths of a turn are a quarter turn");
    let lined = shot(&mut h, 0, |f| {
        f.sprite(sprite, Vec2::new(48.0, 20.0)).unlit().rot90(1).outline(Color::hex(0xff0000));
    });
    for y in 1..H - 1 {
        for x in 1..W - 1 {
            let solid = |x: u32, y: u32| at(&quarter, x, y) != 0;
            let beside = solid(x + 1, y) || solid(x - 1, y) || solid(x, y + 1) || solid(x, y - 1);
            let red = at(&lined, x, y) == 0xff0000;
            assert_eq!(red, !solid(x, y) && beside, "the outline round the turned figure at {x},{y}");
        }
    }
}
