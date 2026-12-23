//! Persistent paint layers (SPEC.md section 13.2). These render for real and need a GPU
//! adapter (a software one is fine).

use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::gfx::LayerCfg;
use voidlith::gfx::paint::{Paint, PaintMode};

type Image = (u32, u32, Vec<u8>);

const FLOOR: u8 = 1;
const WALL: u8 = 2;
const GREY: [u8; 3] = [120, 120, 120];
const RED: [u8; 3] = [200, 30, 30];

fn small() -> GfxConfig {
    GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, ..Default::default() }
}

fn px(img: &Image, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn solid(h: &mut Headless, w: u32, hgt: u32, rgb: [u8; 3]) -> Sprite {
    let rgba: Vec<u8> = (0..w * hgt).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    h.renderer.sprite_from_rgba(w, hgt, &rgba, (0, 0))
}

/// A renderer whose layer `FLOOR` receives paint layer 1 and whose layer `WALL` receives none.
fn setup(cfg: GfxConfig) -> (Headless, Sprite) {
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.set_layer(FLOOR, LayerCfg { paint: 1, ..Default::default() });
    let ground = solid(&mut h, 64, 36, GREY);
    (h, ground)
}

/// Renders a frame whose view's top-left is world pixel `top_left`, with the ground on `layer`
/// filling it, so that image pixel (x, y) is world pixel `top_left + (x, y)`.
fn view(h: &mut Headless, ground: Sprite, top_left: Vec2, layer: u8) -> Image {
    let mut f = h.renderer.begin_frame();
    f.camera(top_left + Vec2::new(32.0, 18.0));
    f.sprite(ground, top_left).layer(layer);
    h.render();
    h.renderer.read_final()
}

#[test]
fn a_stamp_shows_on_a_layer_that_receives_paint_and_not_on_one_that_does_not() {
    let (mut h, ground) = setup(small());
    let blood = solid(&mut h, 8, 8, RED);
    h.renderer.paint(1, Paint::sprite(blood, Vec2::new(10.0, 10.0)));

    let floor = view(&mut h, ground, Vec2::ZERO, FLOOR);
    assert_eq!(px(&floor, 10, 10), RED);
    assert_eq!(px(&floor, 17, 17), RED);
    assert_eq!(px(&floor, 18, 10), GREY, "the stamp is 8 pixels wide");
    assert_eq!(px(&floor, 9, 10), GREY);

    let wall = view(&mut h, ground, Vec2::ZERO, WALL);
    assert_eq!(px(&wall, 12, 12), GREY, "a layer that receives no paint shows none");

    // One stamp across the line between the floor, left, and a wall layer in front of it, right.
    let slate = [90, 100, 130];
    let wall_half = solid(&mut h, 32, 36, slate);
    h.renderer.paint(1, Paint::sprite(blood, Vec2::new(28.0, 20.0)));
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    f.sprite(ground, Vec2::ZERO).layer(FLOOR);
    f.sprite(wall_half, Vec2::new(32.0, 0.0)).layer(WALL);
    h.render();
    let img = h.renderer.read_final();
    assert_eq!(px(&img, 31, 22), RED);
    assert_eq!(px(&img, 32, 22), slate);
    std::fs::create_dir_all("target/shots/paint").unwrap();
    save_png("target/shots/paint/floor_and_wall.png", img.0, img.1, &img.2).unwrap();
}

#[test]
fn paint_stays_without_being_stamped_again() {
    let (mut h, ground) = setup(small());
    let blood = solid(&mut h, 8, 8, RED);
    h.renderer.paint(1, Paint::sprite(blood, Vec2::new(20.0, 5.0)));
    for _ in 0..90 {
        view(&mut h, ground, Vec2::ZERO, FLOOR);
    }
    let img = view(&mut h, ground, Vec2::ZERO, FLOOR);
    assert_eq!(px(&img, 23, 8), RED);
    // Away from it and back: still there.
    view(&mut h, ground, Vec2::new(600.0, 600.0), FLOOR);
    assert_eq!(px(&view(&mut h, ground, Vec2::ZERO, FLOOR), 23, 8), RED);
}

#[test]
fn a_stamp_lands_where_the_same_sprite_would_be_drawn() {
    // Pivot and flips mean the same thing for a stamp as for `frame.sprite`: an asymmetric
    // sprite stamped with each flip covers the pixels the drawn sprite covers, in its colours.
    let (mut h, ground) = setup(small());
    h.renderer.settings = Settings::pixel_art();
    let rgba: Vec<u8> = (0..6 * 5).flat_map(|i| [40 + (i % 6) as u8 * 30, 40 + (i / 6) as u8 * 40, 90, if i % 7 == 3 { 0 } else { 255 }]).collect();
    let shape = h.renderer.sprite_from_rgba(6, 5, &rgba, (1, 4));
    let pos = Vec2::new(20.4, 11.6);
    for (fx, fy) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(ground, Vec2::ZERO).layer(WALL);
        f.sprite(shape, pos).layer(WALL + 1).flip_x(fx).flip_y(fy);
        h.render();
        let drawn = h.renderer.read_final();

        h.renderer.clear_paint(1);
        h.renderer.paint(1, Paint::sprite(shape, pos).flip_x(fx).flip_y(fy));
        let stamped = view(&mut h, ground, Vec2::ZERO, FLOOR);
        assert!(drawn.2 == stamped.2, "flips {fx} {fy}: the stamp is not where the sprite is drawn");
    }
}

#[test]
fn erase_takes_paint_away_where_it_covers() {
    let (mut h, ground) = setup(small());
    let blood = solid(&mut h, 8, 8, RED);
    let rubber = solid(&mut h, 4, 4, [255, 255, 255]);
    h.renderer.paint(1, Paint::sprite(blood, Vec2::new(10.0, 10.0)));
    view(&mut h, ground, Vec2::ZERO, FLOOR);
    h.renderer.paint(1, Paint::sprite(rubber, Vec2::new(12.0, 12.0)).mode(PaintMode::Erase));
    let img = view(&mut h, ground, Vec2::ZERO, FLOOR);
    assert_eq!(px(&img, 13, 13), GREY, "erased");
    assert_eq!(px(&img, 10, 10), RED, "outside the eraser");
    assert_eq!(px(&img, 16, 16), RED, "outside the eraser");
}

#[test]
fn darken_darkens_the_floor_under_it() {
    let (mut h, _) = setup(small());
    let light = [200, 200, 200];
    let ground = solid(&mut h, 64, 36, light);
    let soot = solid(&mut h, 8, 8, [255, 255, 255]);
    h.renderer.paint(1, Paint::sprite(soot, Vec2::new(30.0, 10.0)).mode(PaintMode::Darken).strength(0.5));
    let img = view(&mut h, ground, Vec2::ZERO, FLOOR);
    // Half of the floor's light, in linear terms.
    let c = Color::rgb8(200, 200, 200);
    let want = Color::linear(c.r * 0.5, c.g * 0.5, c.b * 0.5).to_rgb8();
    let got = px(&img, 32, 12);
    assert!(got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 1), "got {got:?}, want {want:?}");
    assert_eq!(px(&img, 40, 12), light, "beside the stamp");
}

#[test]
fn tint_recolours_paint_and_leaves_bare_floor_alone() {
    let (mut h, ground) = setup(small());
    let blood = solid(&mut h, 8, 8, RED);
    let wash = solid(&mut h, 16, 16, [255, 255, 255]);
    let blue = Color::rgb8(30, 40, 180);
    h.renderer.paint(1, Paint::sprite(blood, Vec2::new(10.0, 10.0)));
    h.renderer.paint(1, Paint::sprite(wash, Vec2::new(6.0, 6.0)).mode(PaintMode::Tint).color(blue));
    let img = view(&mut h, ground, Vec2::ZERO, FLOOR);
    assert_eq!(px(&img, 12, 12), [30, 40, 180], "the paint takes the tint");
    assert_eq!(px(&img, 7, 7), GREY, "bare floor under the tint stays bare");
}

#[test]
fn a_stamp_across_chunk_edges_is_whole() {
    let (mut h, ground) = setup(small());
    let blood = solid(&mut h, 8, 8, RED);
    // Across x = 256, and across x = 0 and y = 0, where chunk numbers turn negative.
    for corner in [Vec2::new(252.0, 4.0), Vec2::new(-4.0, -4.0)] {
        h.renderer.paint(1, Paint::sprite(blood, corner));
        let top_left = corner - Vec2::new(10.0, 10.0);
        let img = view(&mut h, ground, top_left, FLOOR);
        for y in 10..18 {
            for x in 10..18 {
                assert_eq!(px(&img, x, y), RED, "{corner}: hole at {x}, {y}");
            }
        }
        assert_eq!(px(&img, 9, 12), GREY);
        assert_eq!(px(&img, 18, 12), GREY);
        assert_eq!(px(&img, 12, 18), GREY);
    }
}

#[test]
fn a_full_pool_evicts_the_chunk_used_least_recently() {
    let (mut h, ground) = setup(GfxConfig { max_paint_chunks: 3, ..small() });
    let blood = solid(&mut h, 8, 8, RED);
    let chunk = |n: f32| Vec2::new(n * 256.0 + 100.0, 100.0);
    let away = Vec2::new(0.0, 5000.0);
    for n in [0.0, 2.0, 4.0] {
        h.renderer.paint(1, Paint::sprite(blood, chunk(n)));
        view(&mut h, ground, away, FLOOR);
    }
    // Looking at the first chunk makes it the most recently used.
    view(&mut h, ground, chunk(0.0), FLOOR);
    h.renderer.paint(1, Paint::sprite(blood, chunk(6.0)));
    view(&mut h, ground, away, FLOOR);
    assert_eq!(h.renderer.paint_dropped(), 0);

    for (n, kept) in [(0.0, true), (2.0, false), (4.0, true), (6.0, true)] {
        let img = view(&mut h, ground, chunk(n), FLOOR);
        assert_eq!(px(&img, 2, 2) == RED, kept, "chunk {n}");
    }
}

#[test]
fn clear_paint_empties_one_layer() {
    let (mut h, ground) = setup(small());
    h.renderer.set_layer(WALL, LayerCfg { paint: 2, ..Default::default() });
    let blood = solid(&mut h, 8, 8, RED);
    h.renderer.paint(1, Paint::sprite(blood, Vec2::new(10.0, 10.0)));
    h.renderer.paint(2, Paint::sprite(blood, Vec2::new(10.0, 10.0)));
    view(&mut h, ground, Vec2::ZERO, FLOOR);
    h.renderer.clear_paint(1);
    // A stamp queued and then cleared before it is drawn is gone too.
    h.renderer.paint(1, Paint::sprite(blood, Vec2::new(30.0, 10.0)));
    h.renderer.clear_paint(1);
    let floor = view(&mut h, ground, Vec2::ZERO, FLOOR);
    assert_eq!(px(&floor, 12, 12), GREY);
    assert_eq!(px(&floor, 32, 12), GREY);
    assert_eq!(px(&view(&mut h, ground, Vec2::ZERO, WALL), 12, 12), RED, "the other paint layer is kept");
}

#[test]
fn a_tile_layer_that_receives_paint_shows_it() {
    let (mut h, _) = setup(small());
    let tile = solid(&mut h, 8, 8, GREY);
    let cells = vec![encode_cell(Some(tile), 0, false); 8 * 5];
    let layers = vec![LayerDesc { name: "floor".into(), layer: FLOOR, cells, ..Default::default() }];
    h.world.add_tilemap(Vec2::ZERO, (8, 5), (8, 8), layers, Vec::new());
    let blood = solid(&mut h, 8, 8, RED);
    h.renderer.paint(1, Paint::sprite(blood, Vec2::new(20.0, 12.0)));
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    h.render();
    let img = h.renderer.read_final();
    assert_eq!(px(&img, 22, 14), RED);
    assert_eq!(px(&img, 30, 14), GREY);
}

#[test]
fn terrain_on_a_layer_that_receives_paint_shows_it() {
    let (mut h, _) = setup(small());
    h.world.create_terrain(64, 36, Vec2::ZERO, FLOOR).generate(|_, _| Some([GREY[0], GREY[1], GREY[2], 255]));
    let blood = solid(&mut h, 8, 8, RED);
    h.renderer.paint(1, Paint::sprite(blood, Vec2::new(40.0, 20.0)));
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    h.render();
    let img = h.renderer.read_final();
    assert_eq!(px(&img, 42, 22), RED);
    assert_eq!(px(&img, 30, 22), GREY);
}

#[test]
fn stamps_past_the_queue_capacity_are_dropped_and_counted() {
    let (mut h, ground) = setup(GfxConfig { max_paint_stamps: 4, ..small() });
    let blood = solid(&mut h, 2, 2, RED);
    for i in 0..6 {
        h.renderer.paint(1, Paint::sprite(blood, Vec2::new(4.0 + i as f32 * 4.0, 4.0)));
    }
    let img = view(&mut h, ground, Vec2::ZERO, FLOOR);
    assert_eq!(h.renderer.paint_dropped(), 2);
    assert_eq!(px(&img, 16, 4), RED, "the fourth stamp is drawn");
    assert_eq!(px(&img, 20, 4), GREY, "the fifth is not");
    view(&mut h, ground, Vec2::ZERO, FLOOR);
    assert_eq!(h.renderer.paint_dropped(), 0, "the count is for the last render");
}
