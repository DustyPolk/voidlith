//! Sway (SPEC.md section 8.4): a sprite drawn with `.sway(amount)` has its
//! rows shifted sideways by whole pixels, the top row by `amount × wind_at(base)` and the base
//! row not at all.

mod common;

use common::assert_golden;
use voidlith::gfx::Sway;
use voidlith::gfx::frame::SpriteBuilder;
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings = Settings::pixel_art();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

/// A reed 3 pixels wide and 9 tall, white, with its pivot at the middle of its base.
fn reed(h: &mut Headless) -> Sprite {
    let rows = ["WWW"; 9];
    h.renderer.sprite_from_rows(&rows, &[('W', 0xffffff)], (1, 9))
}

/// The final image after one frame with the reed drawn at (20, 30) in this wind.
fn draw(wind: Vec2, gust: f32, sway: Option<f32>, flip: bool) -> (u32, u32, Vec<u8>) {
    let mut h = renderer();
    let reed = reed(&mut h);
    (h.renderer.settings.wind, h.renderer.settings.gust) = (wind, gust);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    let s = f.sprite(reed, Vec2::new(20.0, 30.0)).flip_x(flip);
    if let Some(amount) = sway {
        s.sway(amount);
    }
    h.render();
    h.renderer.read_final()
}

/// The leftmost lit x of each lit row, top down, and the row.
fn rows_of(img: &(u32, u32, Vec<u8>)) -> Vec<(u32, u32)> {
    let (w, hgt, px) = img;
    (0..*hgt).filter_map(|y| (0..*w).find(|&x| px[((y * w + x) * 4) as usize] > 128).map(|x| (y, x))).collect()
}

#[test]
fn the_top_row_shifts_by_amount_times_the_wind_and_the_base_stays() {
    // A wind of 1 to the right with no gusts, and an amount of 4: the top row moves 4 pixels,
    // row k above the base round(4 × k / 8) pixels, the base row none.
    let rows = rows_of(&draw(Vec2::new(1.0, 0.0), 0.0, Some(4.0), false));
    assert_eq!(rows.len(), 9);
    let (base_y, base_x) = rows[8];
    assert_eq!((base_y, base_x), (29, 19), "the base row where the sprite was drawn");
    for (i, &(y, x)) in rows.iter().enumerate() {
        let above = 8 - i as u32;
        let want = base_x + (4.0 * above as f32 / 8.0).round() as u32;
        assert_eq!((y, x), (base_y - above, want), "row {above} above the base");
    }
    // Every row is still 3 pixels wide: rows move, they do not stretch.
    let (w, _, px) = draw(Vec2::new(1.0, 0.0), 0.0, Some(4.0), false);
    let top: Vec<u32> = (0..w).filter(|&x| px[((21 * w + x) * 4) as usize] > 128).collect();
    assert_eq!(top, vec![23, 24, 25]);
}

#[test]
fn it_sways_with_the_wind_whichever_way_the_sprite_faces() {
    let left = rows_of(&draw(Vec2::new(-1.0, 0.0), 0.0, Some(3.0), false));
    assert_eq!(left[0].1 + 3, left[8].1, "a wind to the left moves the top left: {left:?}");
    let flipped = rows_of(&draw(Vec2::new(1.0, 0.0), 0.0, Some(3.0), true));
    assert_eq!(flipped[0].1, flipped[8].1 + 3, "a mirrored sprite still sways downwind: {flipped:?}");
}

#[test]
fn with_no_wind_the_sprite_is_unchanged() {
    let still = draw(Vec2::ZERO, 0.0, Some(4.0), false);
    let plain = draw(Vec2::ZERO, 0.0, None, false);
    assert_eq!(still.2, plain.2, "no wind: the same pixels as without sway");
    // And a sprite without sway ignores the wind.
    assert_eq!(draw(Vec2::new(2.0, 0.0), 0.5, None, false).2, plain.2);
}

#[test]
fn golden_grass_and_a_banner_sway_in_gusts() {
    let cfg = GfxConfig { virtual_size: (96, 54), guard: 16, max_sprites: 256, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let r = &mut h.renderer;
    r.settings = Settings::pixel_art();
    r.settings.sky_top = Color::hex(0x2d3350);
    r.settings.sky_bottom = Color::hex(0x6d7a99);
    let grass = r.sprite_from_rows(&[".G.", ".G.", "GG.", ".GG", ".G.", "GG.", ".GG"], &[('G', 0x2f7336)], (1, 7));
    let tall = r.sprite_from_rows(&["..Y..", ".GGG.", "..G..", ".GG..", "..GG.", "..G..", ".GG..", "..G..", "..GG.", "..G..", "..G.."], &[('G', 0x3f8a3a), ('Y', 0xfdf07a)], (2, 11));
    let banner = r.sprite_from_rows(&["PRRRRRR", "PRRRRRR", "PRRWRRR", "PRRRRRR", "P......", "P......", "P......", "P......", "P......", "P......", "P......", "P......"], &[('P', 0x5c3a22), ('R', 0xb03030), ('W', 0xffffff)], (0, 12));
    h.world.create_terrain(96, 54, Vec2::ZERO, 10).generate(|_, y| (y >= 46).then_some([0x5c, 0x3a, 0x22, 255]));
    (r.settings.wind, r.settings.gust) = (Vec2::new(1.2, 0.0), 0.8);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(48.0, 27.0));
    for i in 0..22 {
        let x = 3.0 + i as f32 * 4.3;
        f.sprite(if i % 5 == 2 { tall } else { grass }, Vec2::new(x.floor(), 46.0)).layer(20).sway(if i % 5 == 2 { 3.0 } else { 1.5 });
    }
    f.sprite(banner, Vec2::new(70.0, 46.0)).layer(21).sway(2.0);
    // The same banner unmoved, for comparison: no sway.
    f.sprite(banner, Vec2::new(14.0, 46.0)).layer(21);
    h.render();
    let (w, hgt, got) = h.renderer.read_final();
    std::fs::create_dir_all("target/shots/40").unwrap();
    save_png("target/shots/40/sway.png", w, hgt, &got).unwrap();
    assert_golden("tests/golden/sway.png", w, hgt, &got);
}

fn draw_with(wind: Vec2, gust: f32, tick: u64, how: impl FnOnce(SpriteBuilder<'_>) -> SpriteBuilder<'_>) -> (u32, u32, Vec<u8>) {
    let mut h = renderer();
    let reed = reed(&mut h);
    (h.renderer.settings.wind, h.renderer.settings.gust) = (wind, gust);
    h.renderer.set_time(tick, 0.0, 60.0);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    how(f.sprite(reed, Vec2::new(20.0, 30.0)));
    h.render();
    h.renderer.read_final()
}

#[test]
fn sway_new_through_sway_with_draws_what_sway_draws() {
    for tick in [0, 17, 300] {
        let plain = draw_with(Vec2::new(1.2, 0.0), 0.8, tick, |s| s.sway(3.0));
        let with = draw_with(Vec2::new(1.2, 0.0), 0.8, tick, |s| s.sway_with(Sway::new(3.0)));
        assert_eq!(plain.2, with.2, "tick {tick}");
        assert_ne!(plain.2, draw_with(Vec2::new(1.2, 0.0), 0.8, tick, |s| s).2, "the wind moved the reed at tick {tick}");
    }
}

#[test]
fn a_stiff_trunk_moves_by_the_row_share_to_the_stiffness() {
    let stiff = |stiffness: f32| rows_of(&draw_with(Vec2::new(1.0, 0.0), 0.0, 0, |s| s.sway_with(Sway { amount: 4.0, stir: 0.0, stiffness })));
    let rows = stiff(2.0);
    assert_eq!(rows.len(), 9);
    let base_x = rows[8].1;
    for (i, &(y, x)) in rows.iter().enumerate() {
        let above = 8 - i as u32;
        let want = base_x + (4.0 * (above as f32 / 8.0).powi(2)).round() as u32;
        assert_eq!((y, x), (29 - above, want), "row {above} above the base");
    }
    assert_eq!(rows[0].1 - base_x, 4, "the top row moves the whole amount");
    assert_eq!(rows[7].1, base_x, "a row above the base stays");
    assert_eq!(rows[6].1, base_x, "and the next");
    let (w, _, px) = draw_with(Vec2::new(1.0, 0.0), 0.0, 0, |s| s.sway_with(Sway { amount: 4.0, stir: 0.0, stiffness: 2.0 }));
    for y in 21..30 {
        let lit = (0..w).filter(|&x| px[((y * w + x) * 4) as usize] > 128).count();
        assert_eq!(lit, 3, "row {y} is still 3 pixels wide");
    }
    for stiffness in [3.0f32, 4.0] {
        let rows = stiff(stiffness);
        for (i, &(_, x)) in rows.iter().enumerate() {
            let above = (8 - i) as f32 / 8.0;
            let (got, want) = ((x - rows[8].1) as f32, 4.0 * above.powf(stiffness));
            // A shift of exactly half a pixel may round either way, as the GPU's `pow` lands.
            assert!((got - want).abs() <= 0.5 + 1e-3, "stiffness {stiffness}, row {} above: {got} for {want}", 8 - i);
        }
    }
}

#[test]
fn the_sprites_own_stir_moves_it_in_a_steady_wind() {
    let (wind, amount) = (1.0f32, 4.0f32);
    let top = |tick: u64, sway: Sway| rows_of(&draw_with(Vec2::new(wind, 0.0), 0.0, tick, |s| s.sway_with(sway)))[0].1 as i32;
    let ticks = [0u64, 7, 23, 61, 150, 333, 700, 1500];
    let plain: Vec<i32> = ticks.iter().map(|&t| top(t, Sway::new(amount))).collect();
    assert!(plain.windows(2).all(|p| p[0] == p[1]), "no gusts and no stir: the top row stays put: {plain:?}");
    let stirred: Vec<i32> = ticks.iter().map(|&t| top(t, Sway { amount, stir: 1.0, stiffness: 1.0 })).collect();
    let mut seen = stirred.clone();
    seen.sort();
    seen.dedup();
    assert!(seen.len() >= 2, "the stir moves the top row: {stirred:?}");
    let base = plain[0] - (amount * wind).round() as i32;
    let most = (amount * wind * (1.0 + 2.0)).ceil() as i32;
    for (&t, &x) in ticks.iter().zip(&stirred) {
        assert!((x - base).abs() <= most, "tick {t}: the top row at {x} is more than {most} px from the base at {base}");
    }
}

#[test]
fn a_bad_stir_or_stiffness_draws_as_the_held_or_default_value() {
    let wind = Vec2::new(1.2, 0.0);
    let with = |stir: f32, stiffness: f32| draw_with(wind, 0.5, 40, |s| s.sway_with(Sway { amount: 3.0, stir, stiffness })).2;
    assert_eq!(with(f32::NAN, f32::NAN), with(0.0, 1.0), "not a number takes the Sway::new default");
    assert_eq!(with(f32::INFINITY, f32::NEG_INFINITY), with(0.0, 1.0), "infinities too");
    assert_eq!(with(7.0, 99.0), with(1.0, 4.0), "above the range holds to the top");
    assert_eq!(with(-3.0, -2.0), with(0.0, 1.0), "below the range holds to the bottom");
    assert_ne!(with(1.0, 4.0), with(0.0, 1.0), "and the range's ends differ");
}

#[test]
fn a_silhouette_leaves_a_swaying_sprites_stir_and_stiffness_alone() {
    let plant = Sway { amount: 4.0, stir: 0.7, stiffness: 3.0 };
    let alone = draw_with(Vec2::new(1.0, 0.0), 0.3, 90, |s| s.sway_with(plant)).2;
    assert_eq!(alone, draw_with(Vec2::new(1.0, 0.0), 0.3, 90, |s| s.silhouette(Color::hex(0x00ffff)).sway_with(plant)).2);
    assert_eq!(alone, draw_with(Vec2::new(1.0, 0.0), 0.3, 90, |s| s.sway_with(plant).silhouette(Color::hex(0x00ffff))).2);
}
