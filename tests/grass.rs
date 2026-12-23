use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::{GrassLook, LayerCfg};
use voidlith::sim::time::Time;
use voidlith::sim::{Footsteps, Meadow, MeadowPlan, Rewind};
use glam::{IVec2, UVec2};

const LAYER: u8 = 1;

fn world(w: u32, h: u32, guard: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard, max_sprites: 512, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings = Settings::pixel_art();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.set_layer(LAYER, LayerCfg { y_sort: true, ..Default::default() });
    h
}

fn meadow_at(bases: &[(i32, i32)]) -> Meadow {
    meadow_with(bases, |_| true)
}

fn meadow_with(bases: &[(i32, i32)], keep: impl Fn(&Meadow) -> bool) -> Meadow {
    meadow_of(bases, 1, keep)
}

fn meadow_of(bases: &[(i32, i32)], variants: u8, keep: impl Fn(&Meadow) -> bool) -> Meadow {
    let (min_x, min_y) = (bases.iter().map(|b| b.0).min().unwrap(), bases.iter().map(|b| b.1 - 1).min().unwrap());
    let (max_x, max_y) = (bases.iter().map(|b| b.0).max().unwrap(), bases.iter().map(|b| b.1 - 1).max().unwrap());
    let size = UVec2::new((max_x - min_x + 1) as u32, (max_y - min_y + 1) as u32);
    for map in 0..4096 {
        let plan = MeadowPlan::new(map, IVec2::new(min_x, min_y), size).spacing(UVec2::new(1, 1)).density(1.0).footing(0).variants(variants);
        let ground = |x: u32, y: u32| if bases.contains(&(x as i32 + min_x, y as i32 + min_y + 1)) { [0, 200, 0, 255] } else { [0, 0, 0, 255] };
        let m = Meadow::bake(&plan, ground).unwrap();
        if m.tufts().len() == bases.len() && keep(&m) {
            return m;
        }
    }
    panic!("no map number gave the wanted meadow");
}

fn rgb(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

#[test]
fn a_tuft_is_drawn_on_the_rows_above_its_base() {
    let mut h = world(64, 36, 8);
    let tuft = h.renderer.sprite_from_rows(&["GGG", "GGG", "GGG", "GGG", "GGG", "GGG"], &[('G', 0x20c020)], (1, 6));
    let meadow = meadow_at(&[(20, 30)]);
    let id = h.renderer.add_meadow(&meadow, LAYER, &[tuft]).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    f.grass(id, GrassLook::default());
    h.render();
    let img = h.renderer.read_final();
    assert_ne!(rgb(&img, 20, 29), [0, 0, 0], "last row above the base");
    assert_ne!(rgb(&img, 20, 24), [0, 0, 0], "top row");
    assert_eq!(rgb(&img, 20, 30), [0, 0, 0], "nothing on the base row itself");
    assert_eq!(rgb(&img, 20, 23), [0, 0, 0]);
    let s = h.renderer.grass_stats();
    assert_eq!((s.tufts, s.draws), (1, 1));
}

fn at(img: &(u32, u32, Vec<u8>), top_left: Vec2, x: i32, y: i32) -> [u8; 3] {
    rgb(img, (x as f32 - top_left.x) as u32, (y as f32 - top_left.y) as u32)
}

const GREEN: [u8; 3] = [0x20, 0xc0, 0x20];
const RED: [u8; 3] = [0xe0, 0x20, 0x20];

fn body_kind(h: &mut Headless, kind: usize) -> Sprite {
    let r = |h: &mut Headless, rows: &[&str], pivot| h.renderer.sprite_from_rows(rows, &[('R', 0xe02020)], pivot);
    match kind % 4 {
        1 => r(h, &["RRRR"; 8], (2, 6)),
        3 => r(h, &["RRRR"; 12], (2, 12)),
        _ => r(h, &["RRRR"; 8], (2, 8)),
    }
}

fn eight_bodies(virt: (u32, u32), y0: i32, camera: Vec2, ds: [i32; 8], squash: f32, grass_first: bool, reversed: bool) -> Vec<([u8; 3], [u8; 3])> {
    let mut h = world(virt.0, virt.1, 24);
    let tuft = h.renderer.sprite_from_rows(&["GGG"; 6], &[('G', 0x20c020)], (1, 6));
    let bodies: Vec<Sprite> = (0..8).map(|i| body_kind(&mut h, i)).collect();
    let feet: Vec<(i32, i32)> = (0..8).map(|i| (14 + 16 * i, y0 + 9 * i)).collect();
    let bases: Vec<(i32, i32)> = feet.iter().zip(ds).map(|(&(x, foot), d)| (x, foot + d)).collect();
    let id = h.renderer.add_meadow(&meadow_at(&bases), LAYER, &[tuft]).unwrap();
    let look = GrassLook { squash, push: 0.0, sway: 0.0, ..GrassLook::default() };
    let mut f = h.renderer.begin_frame();
    f.camera(camera);
    if grass_first {
        f.grass(id, look);
    }
    let order: Vec<usize> = if reversed { (0..8).rev().collect() } else { (0..8).collect() };
    for i in order {
        let (x, foot) = feet[i];
        let (pos_y, flip) = match i % 4 {
            1 => (foot - 2, false),
            2 => (foot, true),
            3 => (foot + 6, false),
            _ => (foot, false),
        };
        let b = f.sprite(bodies[i], Vec2::new(x as f32, pos_y as f32)).layer(LAYER).flip_x(flip).treads(4.0);
        if i % 4 == 3 {
            b.crop(0, 6);
        }
    }
    if !grass_first {
        f.grass(id, look);
    }
    h.render();
    let img = h.renderer.read_final();
    let tl = (camera - Vec2::new(virt.0 as f32, virt.1 as f32) * 0.5).floor();
    feet.iter().map(|&(x, foot)| (at(&img, tl, x, foot - 1), at(&img, tl, x, foot - 3))).collect()
}

fn check_order(virt: (u32, u32), y0: i32, camera: Vec2) {
    for squash in [0.45, 1.0] {
        for (grass_first, reversed) in [(false, false), (true, false), (false, true), (true, true)] {
            for shift in 0..3 {
                let ds: [i32; 8] = std::array::from_fn(|i| (i as i32 + shift) % 3 - 1);
                let got = eight_bodies(virt, y0, camera, ds, squash, grass_first, reversed);
                for (i, (low, high)) in got.into_iter().enumerate() {
                    let ctx = format!("body {i} d {} squash {squash} grass first {grass_first} reversed {reversed} camera {camera} height {}", ds[i], virt.1);
                    if ds[i] <= 0 {
                        assert_eq!((low, high), (RED, RED), "a tuft based {} rows from the feet hides the body: {ctx}", ds[i]);
                    } else {
                        assert_eq!(low, GREEN, "the tuft right in front covers the body's last row: {ctx}");
                        assert_eq!(high, if squash < 1.0 { RED } else { GREEN }, "{ctx}");
                    }
                }
            }
        }
    }
}

#[test]
fn eight_bodies_at_once_sort_against_tufts_at_a_whole_screen() {
    check_order((144, 120), 30, Vec2::new(72.0, 60.0));
}

#[test]
fn the_order_holds_at_fractional_cameras() {
    check_order((144, 120), 30, Vec2::new(72.37, 60.62));
    check_order((144, 120), 30, Vec2::new(71.5, 59.5));
}

#[test]
fn the_order_holds_on_the_tallest_image() {
    check_order((144, 2000), 900, Vec2::new(72.25, 1000.75));
}

fn one_tuft_by_a_body(d: i32, look: GrassLook, tuft_x: i32) -> (u32, u32, Vec<u8>) {
    let mut h = world(64, 40, 8);
    let tuft = h.renderer.sprite_from_rows(&["GGGGGGGGG"; 12], &[('G', 0x20c020)], (4, 12));
    let guy = h.renderer.sprite_from_rows(&["RRRR"; 10], &[('R', 0xe02020)], (2, 10));
    let id = h.renderer.add_meadow(&meadow_at(&[(tuft_x, 30 + d)]), LAYER, &[tuft]).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 20.0));
    f.sprite(guy, Vec2::new(32.0, 30.0)).layer(LAYER).treads(4.0);
    f.grass(id, look);
    h.render();
    h.renderer.read_final()
}

fn count(img: &(u32, u32, Vec<u8>), x: u32, rows: std::ops::Range<u32>, color: [u8; 3]) -> u32 {
    rows.filter(|&y| rgb(img, x, y) == color).count() as u32
}

#[test]
fn the_tuft_right_in_front_keeps_slightly_under_half_its_rows_and_one_at_the_feet_keeps_all() {
    let look = GrassLook { push: 0.0, sway: 0.0, ..GrassLook::default() };
    let green_rows = |d| count(&one_tuft_by_a_body(d, look, 32), 36, 0..40, GREEN);
    assert_eq!(green_rows(0), 12, "a tuft on the body's own row keeps its height");
    assert_eq!(green_rows(-3), 12, "and one behind it");
    assert_eq!(green_rows(1), 5, "the nearest tuft in front keeps floor(0.45 * 12) rows, under half of 12");
    assert_eq!(green_rows(2), 6, "one row farther down may be a row taller");
    assert_eq!(green_rows(3), 7);
    assert_eq!(green_rows(8), 12, "far in front it is whole again");
}

#[test]
fn no_upright_tuft_covers_more_of_the_body_than_the_nearest_does() {
    let look = GrassLook { push: 0.0, sway: 0.0, ..GrassLook::default() };
    for d in 1..=9 {
        let img = one_tuft_by_a_body(d, look, 32);
        let covered = count(&img, 31, 20..30, GREEN);
        assert!(covered <= 4, "a tuft based {d} rows in front covers {covered} rows of the body; the limit is floor(0.45 * 12) - 1 = 4");
        if d == 1 {
            assert_eq!(covered, 4, "the nearest tuft covers all of what is allowed, so the check can fail");
        }
    }
}

#[test]
fn squash_does_not_change_which_of_two_tufts_is_nearer() {
    let mut h = world(64, 40, 8);
    let near = h.renderer.sprite_from_rows(&["BBBBB"; 8], &[('B', 0x2020e0)], (2, 8));
    let far = h.renderer.sprite_from_rows(&["GGGGG"; 8], &[('G', 0x20c020)], (2, 8));
    let guy = h.renderer.sprite_from_rows(&["RRRR"; 10], &[('R', 0xe02020)], (2, 10));
    let meadow = meadow_of(&[(30, 31), (31, 32)], 2, |m| m.tufts()[0].variant() == 0 && m.tufts()[1].variant() == 1);
    let id = h.renderer.add_meadow(&meadow, LAYER, &[far, near]).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 20.0));
    f.sprite(guy, Vec2::new(31.0, 30.0)).layer(LAYER).treads(4.0);
    f.grass(id, GrassLook { push: 0.0, sway: 0.0, ..GrassLook::default() });
    h.render();
    let img = h.renderer.read_final();
    let blue = [0x20, 0x20, 0xe0];
    assert_eq!(rgb(&img, 28, 29), GREEN, "the far tuft alone");
    assert_eq!(rgb(&img, 33, 31), blue, "the near tuft alone, a row taller");
    assert_eq!(rgb(&img, 30, 29), blue, "where they overlap, the tuft based a row lower is in front");
    assert_eq!((rgb(&img, 28, 27), rgb(&img, 33, 27)), ([0, 0, 0], [0, 0, 0]), "nothing above the squashed rows");
}

const REED: [&str; 12] = ["..Y..", ".GGG.", "..G..", ".GG..", "..GG.", "..G..", ".GG..", "..G..", "..GG.", ".GGG.", "GGGGG", "GGGGG"];

fn reed_legend() -> [(char, u32); 2] {
    [('G', 0x3f8a3a), ('Y', 0xfdf07a)]
}

fn wind_picture(grass: bool, wind: Vec2, gust: f32, blast: bool, time: (u64, u64)) -> (u32, u32, Vec<u8>) {
    let mut h = world(64, 36, 8);
    let reed = h.renderer.sprite_from_rows(&REED, &reed_legend(), (2, 12));
    (h.renderer.settings.wind, h.renderer.settings.gust) = (wind, gust);
    h.renderer.set_time(time.0, 0.0, 60.0);
    h.renderer.set_world_tick(time.1);
    let id = grass.then(|| h.renderer.add_meadow(&meadow_with(&[(30, 30)], |m| !m.tufts()[0].mirrored()), LAYER, &[reed]).unwrap());
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    if blast {
        f.push_blast(Vec2::new(26.0, 28.0), 2.0, 14.0);
    }
    match id {
        Some(id) => f.grass(id, GrassLook { variation: 0.0, ..GrassLook::default() }),
        None => _ = f.sprite(reed, Vec2::new(30.0, 30.0)).layer(LAYER).sway(2.0),
    }
    h.render();
    h.renderer.read_final()
}

#[test]
fn at_variation_zero_a_tuft_is_pixel_for_pixel_a_sway_sprite() {
    let wind = Vec2::new(1.3, 0.0);
    for (gust, blast, time) in [(0.0, false, (0, 0)), (0.6, false, (37, 37)), (0.6, true, (11, 11)), (0.0, true, (0, 0))] {
        let tuft = wind_picture(true, wind, gust, blast, time);
        let sprite = wind_picture(false, wind, gust, blast, time);
        let still = wind_picture(false, Vec2::ZERO, 0.0, false, (0, 0));
        assert_ne!(sprite.2, still.2, "the wind moves the sprite (gust {gust}, blast {blast})");
        assert!(tuft.2 == sprite.2, "the tuft and the sprite differ at gust {gust}, blast {blast}, tick {time:?}");
    }
}

#[test]
fn a_held_world_holds_the_gusts_of_tufts_as_of_trees() {
    let wind = Vec2::new(1.3, 0.0);
    let a = wind_picture(true, wind, 0.8, false, (40, 40));
    let held = wind_picture(true, wind, 0.8, false, (400, 40));
    assert_eq!(a.2, held.2, "the world's tick, not the game's, moves the gusts");
    assert_ne!(a.2, wind_picture(true, wind, 0.8, false, (400, 400)).2, "and they do move with it");
}

const ROW_COLOURS: [u32; 12] = [0xff0000, 0xff8000, 0xffff00, 0x80ff00, 0x00ff00, 0x00ff80, 0x00ffff, 0x0080ff, 0x0000ff, 0x8000ff, 0xff00ff, 0xff0080];

fn drawn_rows(d: i32, push: f32) -> Vec<(usize, i32)> {
    let mut h = world(64, 40, 8);
    let rows: Vec<String> = (0..12).map(|r| format!("{}{}{}", (b'a' + r as u8) as char, (b'a' + r as u8) as char, (b'a' + r as u8) as char)).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let legend: Vec<(char, u32)> = (0..12).map(|r| ((b'a' + r as u8) as char, ROW_COLOURS[r])).collect();
    let tuft = h.renderer.sprite_from_rows(&rows, &legend, (1, 12));
    let guy = h.renderer.sprite_from_rows(&["RRRR"; 10], &[('R', 0xe02020)], (2, 10));
    let id = h.renderer.add_meadow(&meadow_with(&[(30, 30 + d)], |m| !m.tufts()[0].mirrored()), LAYER, &[tuft]).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 20.0));
    f.sprite(guy, Vec2::new(38.0, 30.0)).layer(LAYER).treads(4.0);
    f.grass(id, GrassLook { variation: 0.0, push, sway: 0.0, ..GrassLook::default() });
    h.render();
    let img = h.renderer.read_final();
    let colour = |c: u32| [(c >> 16) as u8, (c >> 8) as u8, c as u8];
    let mut out = Vec::new();
    for y in 0..40 {
        let row: Vec<u32> = (0..36).filter(|&x| ROW_COLOURS.iter().any(|&c| rgb(&img, x, y) == colour(c))).collect();
        if row.is_empty() {
            continue;
        }
        let art = ROW_COLOURS.iter().position(|&c| rgb(&img, row[0], y) == colour(c)).unwrap();
        assert!(row.iter().all(|&x| rgb(&img, x, y) == colour(ROW_COLOURS[art])), "row {y} mixes the colours of two rows of art");
        assert_eq!((row.len(), row[row.len() - 1] - row[0]), (3, 2), "row {y} is still 3 pixels wide and whole");
        out.push((art, row[0] as i32 - 29));
    }
    out
}

#[test]
fn every_drawn_row_is_a_row_of_art_moved_by_whole_pixels_at_the_strongest_bend() {
    for (d, push) in [(0, 4.0), (1, 4.0), (0, 0.5), (3, 4.0)] {
        let rows = drawn_rows(d, push);
        assert!(!rows.is_empty());
        assert_eq!(rows[rows.len() - 1], (11, 0), "the base row is the art's last row and does not move (d {d}, push {push})");
        assert_eq!(rows[0].0, 0, "the tip is kept (d {d}, push {push})");
        for pair in rows.windows(2) {
            assert!(pair[0].0 < pair[1].0, "rows keep their order: {rows:?}");
            assert!((pair[0].1 - pair[1].1).abs() <= 1, "neighbouring rows are at most a pixel apart: {rows:?} (d {d}, push {push})");
        }
        if push >= 4.0 {
            let n = rows.len() as i32;
            assert_eq!(rows[0].1.abs(), n - 1, "at the strongest bend the tip is 45 degrees from the base: {rows:?}");
        }
    }
    let squashed = drawn_rows(1, 4.0);
    assert!(squashed.len() < 12 && squashed.len() > 1, "a squashed tuft drops rows: {}", squashed.len());
}

fn dense_ground_meadow(h: &mut Headless, size: (u32, u32)) -> (voidlith::gfx::MeadowId, Meadow) {
    let a = h.renderer.sprite_from_rows(&[".G.", ".GG", "GGG", "GGG", ".GG", "GGG", "GGG", "GGG", "GGG", "GGG"], &[('G', 0x2f9a36)], (1, 10));
    let b = h.renderer.sprite_from_rows(&["..Y..", ".GGG.", ".GGG.", "GGGGG", "GGGGG", "GGGGG", "GGGGG", "GGGGG"], &[('G', 0x3fba3a), ('Y', 0xfdf07a)], (2, 8));
    let plan = MeadowPlan::new(5, IVec2::new(-20, -20), UVec2::new(size.0, size.1)).spacing(UVec2::new(3, 3)).density(0.9).variants(2);
    let meadow = Meadow::bake(&plan, |_, _| [30, 170, 40, 255]).unwrap();
    (h.renderer.add_meadow(&meadow, LAYER, &[a, b]).unwrap(), meadow)
}

#[test]
fn the_picture_is_the_same_with_one_band_two_hundred_or_every_row() {
    let mut pictures = Vec::new();
    let mut stats = Vec::new();
    for bands in [1, 200, 65_536] {
        let mut h = world(64, 36, 2);
        let (id, _) = dense_ground_meadow(&mut h, (120, 400));
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 200.0));
        f.grass(id, GrassLook { bands, ..GrassLook::default() });
        h.render();
        pictures.push(h.renderer.read_final());
        stats.push(h.renderer.grass_stats());
    }
    let lit = pictures[0].2.chunks(4).filter(|p| p[..3] != [0, 0, 0]).count();
    assert!(lit > 800, "the view holds grass: {lit} lit pixels");
    assert!(pictures[0].2 == pictures[1].2 && pictures[0].2 == pictures[2].2, "the bands change nothing about the picture");
    let [one, two_hundred, every] = [stats[0], stats[1], stats[2]];
    assert_eq!((one.bands, one.bands_drawn, one.tufts_drawn), (1, 1, one.tufts), "one band is the whole map");
    assert_eq!(two_hundred.bands, 200);
    assert!(two_hundred.bands_drawn < 40 && two_hundred.tufts_drawn * 4 < two_hundred.tufts, "{two_hundred:?}");
    assert!(every.bands > 300 && every.tufts_drawn < two_hundred.tufts_drawn, "more bands cut closer: {every:?}");
    assert!(two_hundred.draws == 1 && every.draws == 1, "a meadow larger than the view is one draw");
}

#[test]
fn a_meadow_asked_for_nothing_draws_nothing_and_a_frame_without_grass_builds_no_pipeline() {
    let mut h = world(64, 36, 8);
    let before = h.renderer.compiled_pipeline_count();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    f.sprite(Sprite::WHITE, Vec2::new(10.0, 10.0)).layer(LAYER);
    h.render();
    assert_eq!(h.renderer.compiled_pipeline_count(), before, "no pipeline exists before add_meadow");
    assert_eq!(h.renderer.grass_stats(), Default::default());
    let (id, _) = dense_ground_meadow(&mut h, (60, 60));
    assert_eq!(h.renderer.compiled_pipeline_count(), before + 1, "add_meadow builds the one pipeline");
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    h.render();
    assert_eq!(h.renderer.grass_stats(), Default::default(), "a meadow nobody asked for costs no draw");
    assert!(h.renderer.remove_meadow(id) && !h.renderer.remove_meadow(id), "an old id names nothing");
    let (second, _) = dense_ground_meadow(&mut h, (60, 60));
    assert_ne!(id, second, "a later meadow never takes an old id");
    assert_eq!(h.renderer.compiled_pipeline_count(), before + 1, "a second meadow shares the pipeline");
}

#[test]
fn add_meadow_refuses_what_it_cannot_draw_and_does_not_crash() {
    let mut h = world(64, 36, 8);
    let tuft = h.renderer.sprite_from_rows(&["GGG"; 6], &[('G', 0x20c020)], (1, 6));
    let meadow = meadow_at(&[(10, 10)]);
    assert!(h.renderer.add_meadow(&meadow, 2, &[tuft]).unwrap_err().contains("y-sorted"), "layer 2 is not y-sorted");
    let two = meadow_of(&[(10, 10), (11, 10)], 2, |_| true);
    assert!(h.renderer.add_meadow(&two, LAYER, &[tuft]).is_err(), "fewer sprites than variants");
    assert!(h.renderer.add_meadow(&meadow, LAYER, &[Sprite(60_000)]).is_err(), "a sprite the atlas never gave out");
    let ids: Vec<_> = (0..8).map(|_| h.renderer.add_meadow(&meadow, LAYER, &[tuft]).unwrap()).collect();
    assert!(h.renderer.add_meadow(&meadow, LAYER, &[tuft]).is_err(), "at most 8 meadows");
    assert!(h.renderer.remove_meadow(ids[3]));
    assert!(h.renderer.add_meadow(&meadow, LAYER, &[tuft]).is_ok(), "a freed slot is reused");
}

#[test]
fn a_replaced_taller_sprite_is_drawn_at_once_and_not_culled() {
    let mut h = world(64, 36, 2);
    let tuft = h.renderer.sprite_from_rows(&["GGG"; 6], &[('G', 0x20c020)], (1, 6));
    let meadow = meadow_at(&[(30, 0), (30, 46)]);
    let id = h.renderer.add_meadow(&meadow, LAYER, &[tuft]).unwrap();
    let draw = |h: &mut Headless| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.grass(id, GrassLook { bands: 65_536, ..GrassLook::default() });
        h.render();
        h.renderer.read_final()
    };
    assert_eq!(rgb(&draw(&mut h), 30, 30), [0, 0, 0], "the short tuft's tip is below the view");
    let tall: Vec<u8> = (0..3 * 20).flat_map(|_| [0x20, 0xc0, 0x20, 255]).collect();
    h.renderer.replace_sprite(tuft, 3, 20, &tall, None, (1, 20)).unwrap();
    assert_eq!(rgb(&draw(&mut h), 30, 30), GREEN, "the taller art shows at once");
}

#[test]
fn grass_over_a_silhouette_body_shows_grass_and_a_nearer_body_still_shows_the_silhouette() {
    let flat = Color::hex(0x2040ff);
    let flat_rgb = [0x20, 0x40, 0xff];
    let mut h = world(64, 40, 8);
    let tuft = h.renderer.sprite_from_rows(&["GGGGGGGGG"; 12], &[('G', 0x20c020)], (4, 12));
    let guy = h.renderer.sprite_from_rows(&["RRRR"; 10], &[('R', 0xe02020)], (2, 10));
    let front = h.renderer.sprite_from_rows(&["WWWWWWWWWW"; 6], &[('W', 0xf0f0f0)], (5, 6));
    let id = h.renderer.add_meadow(&meadow_at(&[(32, 31)]), LAYER, &[tuft]).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 20.0));
    f.sprite(guy, Vec2::new(32.0, 30.0)).layer(LAYER).treads(4.0).silhouette(flat);
    f.grass(id, GrassLook { push: 0.0, sway: 0.0, ..GrassLook::default() });
    h.render();
    let img = h.renderer.read_final();
    assert_eq!(rgb(&img, 31, 29), GREEN, "the tuft covers the body's last row, as grass and not as a silhouette");
    assert_eq!(rgb(&img, 31, 24), RED, "the rest of the body shows");
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 20.0));
    f.sprite(guy, Vec2::new(32.0, 30.0)).layer(LAYER).silhouette(flat);
    f.sprite(front, Vec2::new(32.0, 33.0)).layer(LAYER);
    h.render();
    let img = h.renderer.read_final();
    assert_eq!(rgb(&img, 31, 28), flat_rgb, "where a sprite in front hides the body, the silhouette shows");
}

#[test]
fn a_tuft_writes_the_same_scene_buffers_as_a_sprite_with_aux_data() {
    use voidlith::gfx::BufferView;
    let mut h = world(64, 36, 8);
    let n = 5 * 8;
    let rgba: Vec<u8> = (0..n).flat_map(|i| [40 + i as u8 * 3, 160, 60, 255]).collect();
    let aux: Vec<u8> = (0..n).flat_map(|i| [200, 90, 50 + i as u8, 128 | 40]).collect();
    let tuft = h.renderer.add_sprite(5, 8, &rgba, Some(&aux), (2, 8)).unwrap();
    let id = h.renderer.add_meadow(&meadow_with(&[(30, 30)], |m| !m.tufts()[0].mirrored()), LAYER, &[tuft]).unwrap();
    let look = GrassLook { sway: 0.0, ..GrassLook::default() };
    let mut views = Vec::new();
    for grass in [true, false] {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        if grass {
            f.grass(id, look);
        } else {
            f.sprite(tuft, Vec2::new(30.0, 30.0)).layer(LAYER);
        }
        h.render();
        views.push([BufferView::Albedo, BufferView::Normal, BufferView::Material].map(|v| h.renderer.read_buffer(v).2));
    }
    assert!(views[0][0].chunks(4).any(|p| p[..3] != [0, 0, 0]), "something is drawn");
    for (i, name) in ["albedo", "normal", "material"].iter().enumerate() {
        assert!(views[0][i] == views[1][i], "the {name} buffer differs from a plain sprite's");
    }
}

fn tip_x(img: &(u32, u32, Vec<u8>)) -> Option<i32> {
    (0..img.1).find_map(|y| (0..img.0).find(|&x| rgb(img, x, y) == [0xfd, 0xf0, 0x7a]).map(|x| x as i32))
}

fn footprint_picture(age_ticks: u32, alpha: f32) -> (u32, u32, Vec<u8>) {
    let mut h = world(64, 36, 8);
    let reed = h.renderer.sprite_from_rows(&REED, &reed_legend(), (2, 12));
    let id = h.renderer.add_meadow(&meadow_with(&[(30, 30)], |m| !m.tufts()[0].mirrored()), LAYER, &[reed]).unwrap();
    let time = Time::new(60);
    let mut steps = Footsteps::new();
    steps.walk(0, Vec2::new(24.0, 30.0), Vec2::new(26.0, 30.0));
    for _ in 0..age_ticks {
        steps.tick(&time);
    }
    h.renderer.set_time(500, alpha, 60.0);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    f.grass(id, GrassLook { variation: 0.0, ..GrassLook::default() });
    f.footsteps(&steps);
    h.render();
    h.renderer.read_final()
}

#[test]
fn grass_springs_away_from_a_footprint_then_back_past_it_then_settles() {
    assert_eq!(tip_x(&footprint_picture(0, 0.0)), Some(35), "a fresh footprint 4 pixels to the left pushes the tip by whole(6 * 0.8)");
    let back = tip_x(&footprint_picture(21, 0.0)).unwrap();
    assert!(back < 30, "half a spring later it leans the other way: {back}");
    assert_eq!(tip_x(&footprint_picture(238, 0.0)), Some(30), "an old footprint no longer moves it");
}

#[test]
fn a_frame_drawn_at_two_alphas_in_one_tick_shows_the_same_spring() {
    assert!(footprint_picture(7, 0.0).2 == footprint_picture(7, 0.8).2);
    assert!(footprint_picture(7, 0.0).2 != footprint_picture(8, 0.0).2, "the spring does move from tick to tick");
}

#[derive(Clone)]
struct Walker {
    pos: Vec2,
    steps: Footsteps,
    meadow: voidlith::gfx::MeadowId,
}

impl Walker {
    fn init(ctx: &mut Ctx) -> Walker {
        ctx.gfx.settings.sky_top = Color::BLACK;
        ctx.gfx.settings.sky_bottom = Color::BLACK;
        ctx.gfx.set_layer(LAYER, LayerCfg { y_sort: true, ..Default::default() });
        let tuft = ctx.gfx.sprite_from_rows(&REED, &reed_legend(), (2, 12));
        let plan = MeadowPlan::new(3, IVec2::ZERO, UVec2::new(160, 50)).spacing(UVec2::new(3, 3));
        let meadow = Meadow::bake(&plan, |_, _| [30, 170, 40, 255]).unwrap();
        Walker { pos: Vec2::new(4.0, 30.0), steps: Footsteps::new(), meadow: ctx.gfx.add_meadow(&meadow, LAYER, &[tuft]).unwrap() }
    }
}

impl Game for Walker {
    fn update(&mut self, ctx: &mut Ctx) {
        let before = self.pos;
        self.pos.x += 3.0;
        self.steps.walk(0, before, self.pos);
        self.steps.tick(&ctx.time);
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(80.0, 25.0));
        frame.grass(self.meadow, GrassLook { variation: 0.0, sway: 0.0, ..GrassLook::default() });
        frame.footsteps(&self.steps);
    }
}

#[test]
fn a_rewound_game_shows_the_footprints_of_that_tick() {
    let mut cfg = Config::new("grass rewind");
    cfg.gfx = GfxConfig { virtual_size: (160, 50), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Walker::init).unwrap();
    let mut ring = Rewind::new(256);
    let mut play = |h: &mut HeadlessGame<Walker>, n: usize| {
        for _ in 0..n {
            h.engine.record(&mut ring);
            h.step();
        }
        h.engine.record(&mut ring);
        h.render();
        (h.engine.time.tick, h.engine.renderer.read_final().2)
    };
    let (tick, then) = play(&mut h, 12);
    let (_, later) = play(&mut h, 20);
    assert!(then != later, "twenty ticks on, the footprints are elsewhere");
    assert_eq!(h.engine.rewind(&mut ring, tick), Ok(tick));
    h.render();
    assert!(h.engine.renderer.read_final().2 == then, "after the rewind the grass shows the footprints of that tick");
    assert!(h.engine.renderer.grass_stats().footprints > 0, "and there were footprints to show");
}

#[cfg(all(feature = "gfx-precompiled-spirv", feature = "wgpu-wgsl"))]
#[test]
fn the_precompiled_spirv_and_the_wgsl_draw_the_same_grass() {
    use voidlith::gfx::gpu::Gpu;
    let run = |spirv: bool| {
        let mut gpu = Gpu::headless().unwrap();
        if !spirv {
            gpu.disable_precompiled_spirv();
        }
        let cfg = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
        let out = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("grass parity output"),
            size: wgpu::Extent3d { width: 64, height: 36, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = out.create_view(&Default::default());
        let mut r = Renderer::new(gpu, cfg, wgpu::TextureFormat::Rgba8UnormSrgb).unwrap();
        assert_eq!(r.uses_precompiled_spirv(), spirv && r.gpu.info.backend == wgpu::Backend::Vulkan);
        r.settings.wind = Vec2::new(1.0, 0.0);
        r.set_layer(LAYER, LayerCfg { y_sort: true, ..Default::default() });
        let reed = r.sprite_from_rows(&REED, &reed_legend(), (2, 12));
        let guy = r.sprite_from_rows(&["RRRR"; 10], &[('R', 0xe02020)], (2, 10));
        let plan = MeadowPlan::new(2, IVec2::ZERO, UVec2::new(64, 40)).spacing(UVec2::new(3, 3));
        let id = r.add_meadow(&Meadow::bake(&plan, |_, _| [30, 170, 40, 255]).unwrap(), LAYER, &[reed]).unwrap();
        let mut f = r.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(guy, Vec2::new(30.0, 24.0)).layer(LAYER).treads(4.0);
        f.grass(id, GrassLook::default());
        r.render(&view, (64, 36), &voidlith::sim::WorldSlot::new());
        r.read_final().2
    };
    let (a, b) = (run(true), run(false));
    assert!(a.chunks(4).filter(|p| p[1] > 0).count() > 500, "grass is drawn");
    let max = a.iter().zip(&b).map(|(&x, &y)| x.abs_diff(y)).max().unwrap();
    assert!(max <= 1, "SPIR-V and WGSL differ by {max}");
}

#[derive(Clone)]
struct OneTuft {
    meadow: voidlith::gfx::MeadowId,
}

impl OneTuft {
    fn init(ctx: &mut Ctx) -> OneTuft {
        ctx.gfx.settings.sky_top = Color::BLACK;
        ctx.gfx.settings.sky_bottom = Color::BLACK;
        ctx.gfx.settings.lighting = false;
        ctx.gfx.set_layer(LAYER, LayerCfg { y_sort: true, ..Default::default() });
        let tuft = ctx.gfx.sprite_from_rows(&["GGG"; 6], &[('G', 0x20c020)], (1, 6));
        OneTuft { meadow: ctx.gfx.add_meadow(&meadow_at(&[(30, 30)]), LAYER, &[tuft]).unwrap() }
    }
}

impl Game for OneTuft {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(32.0, 18.0));
        f.grass(self.meadow, GrassLook::default());
    }
}

#[test]
fn grass_wgsl_hot_reloads_and_a_broken_edit_keeps_the_last_pipeline() {
    let dir = std::env::temp_dir().join(format!("voidlith-grass-hr-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/shaders")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) == Some("wgsl") {
            std::fs::copy(&path, dir.join(path.file_name().unwrap())).unwrap();
        }
    }
    let mut cfg = Config::new("grass hot reload");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, OneTuft::init).unwrap();
    h.engine.renderer.set_engine_shader_dir(Some(dir.clone()));
    h.engine.hot_reload.enabled = true;
    h.step();
    assert_eq!(rgb(&h.engine.renderer.read_final(), 30, 28), GREEN);

    let path = dir.join("grass.wgsl");
    let text = std::fs::read_to_string(&path).unwrap();
    let edited = text.replacen("var m = standard(sprite_in(s));", "var m = standard(sprite_in(s));\n    m.albedo = vec3f(1.0, 0.0, 0.0);", 1);
    assert_ne!(text, edited);
    std::fs::write(&path, edited).unwrap();
    for _ in 0..35 {
        h.step();
    }
    assert!(h.engine.renderer.shader_errors().is_empty(), "{:?}", h.engine.renderer.shader_errors());
    assert_eq!(rgb(&h.engine.renderer.read_final(), 30, 28), [255, 0, 0], "the edited grass shader draws");

    std::fs::write(&path, "fn broken( {").unwrap();
    for _ in 0..35 {
        h.step();
    }
    let errs = h.engine.renderer.take_shader_errors();
    assert!(errs.iter().any(|e| e.contains("grass.wgsl")), "{errs:?}");
    assert_eq!(rgb(&h.engine.renderer.read_final(), 30, 28), [255, 0, 0], "a broken edit keeps the last working pipeline");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "debug-overlay")]
#[test]
fn the_debug_view_draws_each_foot_cut_where_the_sides_change_and_the_bands_it_drew() {
    let mut h = world(64, 40, 8);
    let tuft = h.renderer.sprite_from_rows(&["GGGGGGGGG"; 12], &[('G', 0x20c020)], (4, 12));
    let guy = h.renderer.sprite_from_rows(&["RRRR"; 10], &[('R', 0xe02020)], (2, 10));
    let id = h.renderer.add_meadow(&meadow_at(&[(24, 29), (40, 31)]), LAYER, &[tuft]).unwrap();
    let draw = |h: &mut Headless, debug: bool| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 20.0));
        f.sprite(guy, Vec2::new(32.0, 30.0)).layer(LAYER).treads(4.0);
        f.grass(id, GrassLook { push: 0.0, sway: 0.0, debug, bands: 8, ..GrassLook::default() });
        h.render();
        (h.renderer.read_final(), h.read_output())
    };
    let (plain, plain_out) = draw(&mut h, false);
    let (seen, out) = draw(&mut h, true);
    let s = h.renderer.grass_stats();
    assert_eq!((s.bands, s.bands_drawn), (3, 3), "one band for each of the 3 rows: {s:?}");
    assert!(out.2 != plain_out.2, "the debug view draws lines over the picture");
    let behind = rgb(&seen, 24, 26);
    let front = rgb(&seen, 40, 29);
    assert!(behind[2] > behind[1] && behind[2] > behind[0], "a tuft behind the cut is blue: {behind:?}");
    assert!(front[0] > front[1] && front[0] > front[2], "a tuft in front of it is orange: {front:?}");
    assert_eq!(rgb(&plain, 24, 26), GREEN, "and green without the view");
    let px = |x: u32, y: u32| rgb(&out, x, y);
    let cut: Vec<[u8; 3]> = (28..32).map(|y| px(32, y)).collect();
    assert!(cut.contains(&[0xff, 0x7f, 0x10]), "the foot cut is drawn on row 30: {cut:?}");
}
