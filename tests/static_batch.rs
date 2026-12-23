//! Static batches (SPEC.md section 8.6): scenery given to the graphics card
//! once and drawn every frame with no work on the CPU for each sprite, culled by chunks of
//! 256 by 256 pixels.

use voidlith::gfx::frame::SpriteBuilder;
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::LayerCfg;
use voidlith::gfx::batch::{MAX_BATCHES, StaticBatch};

const SCENERY: usize = 10_000;
/// The scenery covers this square of the world, and a parallax layer moves at half speed.
const AREA: f32 = 1024.0;
const FAR: u8 = 3;

struct Art {
    rock: Sprite,
    tuft: Sprite,
    post: Sprite,
}

fn renderer(max_sprites: usize) -> (Headless, Art) {
    let cfg = GfxConfig { virtual_size: (320, 180), max_sprites, max_fx: 16_384, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let r = &mut h.renderer;
    r.settings.sky_top = Color::hex(0x101828);
    r.settings.sky_bottom = Color::hex(0x203040);
    r.settings.ambient = Color::linear(0.3, 0.3, 0.35);
    (r.settings.wind, r.settings.gust) = (Vec2::new(1.5, 0.0), 0.6);
    r.set_layer(FAR, LayerCfg { parallax: Vec2::splat(0.5), ..Default::default() });
    r.set_time(100, 0.0, 60.0);
    let rock = r.sprite_from_rows(&[".aaa..", "abbba.", "abcbba", "abbbba", ".aaaa."], &[('a', 0x303848), ('b', 0x606878), ('c', 0x9098a8)], (3, 4));
    let tuft = r.sprite_from_rows(&["..d...", ".dd.d.", ".dedd.", "dddedd", "eeeeee"], &[('d', 0x40a040), ('e', 0x206020)], (3, 4));
    let post = r.sprite_from_rows(&["ff", "fg", "fg", "fg", "fg", "fg", "ff"], &[('f', 0x705030), ('g', 0xa07848)], (1, 6));
    (h, Art { rock, tuft, post })
}

/// Where scenery piece `i` goes, which sprite it is, and its settings. No two pieces share a
/// layer and an order, so which is in front never depends on the order they are drawn in.
fn piece(art: &Art, i: usize) -> (Sprite, Vec2) {
    let a = (i as f32 * 0.618_034).fract();
    let b = (i as f32 * 0.414_213 + 0.37).fract();
    let s = match i % 3 {
        0 => art.rock,
        1 => art.tuft,
        _ => art.post,
    };
    (s, Vec2::new(a * AREA - 100.0, b * AREA - 100.0))
}

fn settings(i: usize, b: SpriteBuilder<'_>) -> SpriteBuilder<'_> {
    let layer = 1 + (i / 256 % 40) as u8;
    let b = b.layer(layer).order((i % 256) as u8).flip_x(i.is_multiple_of(5)).flip_y(i.is_multiple_of(17));
    match i % 11 {
        0 => b.tint(Color::rgb8(255, 200, 160)),
        1 => b.outline(Color::hex(0x101010)),
        2 => b.sway(2.0),
        3 => b.wobble(1.0, 0.3, 0.5),
        4 => b.rotate(0.6),
        5 => b.casts_shadow().emissive(0.5),
        6 => b.opacity(0.6),
        7 if i.is_multiple_of(7) => b.silhouette(Color::hex(0x60c0ff)),
        8 => b.unlit(),
        _ => b,
    }
}

fn lamp(f: &mut Frame) {
    let at = f.camera_center() + Vec2::new(-40.0, -20.0);
    f.light(Light::point(at, 120.0).color(Color::hex(0xffd8a0)).intensity(1.5));
}

fn draw_one_by_one(h: &mut Headless, art: &Art, camera: Vec2) -> (u32, u32, Vec<u8>) {
    let mut f = h.renderer.begin_frame();
    f.camera(camera);
    lamp(&mut f);
    for i in 0..SCENERY {
        let (s, pos) = piece(art, i);
        settings(i, f.sprite(s, pos));
    }
    h.render();
    assert_eq!(h.renderer.dropped(), 0);
    h.renderer.read_final()
}

fn batch_of(art: &Art, n: usize) -> StaticBatch {
    let mut b = StaticBatch::new();
    for i in 0..n {
        let (s, pos) = piece(art, i);
        settings(i, b.sprite(s, pos));
    }
    assert_eq!(b.dropped(), 0);
    b
}

fn draw_batched(h: &mut Headless, camera: Vec2) -> (u32, u32, Vec<u8>) {
    let mut f = h.renderer.begin_frame();
    f.camera(camera);
    lamp(&mut f);
    assert_eq!(f.sprite_count(), 0, "a batch records nothing in the frame");
    h.render();
    h.renderer.read_final()
}

const VIEWS: [Vec2; 4] = [Vec2::new(160.0, 90.0), Vec2::new(512.0, 400.0), Vec2::new(250.5, 700.25), Vec2::new(860.0, 130.0)];

#[test]
fn a_batch_draws_the_same_picture_as_its_sprites_one_by_one() {
    let (mut one, art) = renderer(SCENERY);
    let (mut many, art2) = renderer(16);
    let batch = batch_of(&art2, SCENERY);
    many.renderer.static_batch(&batch).unwrap();
    let dir = std::path::Path::new("target/shots/72a");
    std::fs::create_dir_all(dir).unwrap();
    for (n, &camera) in VIEWS.iter().enumerate() {
        let a = draw_one_by_one(&mut one, &art, camera);
        let b = draw_batched(&mut many, camera);
        if n < 2 {
            voidlith::headless::save_png(dir.join(format!("view{n}_one_by_one.png")), a.0, a.1, &a.2).unwrap();
            voidlith::headless::save_png(dir.join(format!("view{n}_batched.png")), b.0, b.1, &b.2).unwrap();
        }
        let differ = a.2.chunks(4).zip(b.2.chunks(4)).filter(|(p, q)| p != q).count();
        assert_eq!(differ, 0, "view {n} at {camera}: {differ} pixels differ");
        let (chunks, draws) = many.renderer.batch_chunks_drawn();
        assert!(chunks > 0 && draws > 0, "view {n}: something of the batch is in view");
        // The view, 384 by 244 internal pixels, touches at most 3 by 3 chunks on each layer.
        assert!(draws <= 41 * 3 * 2, "view {n}: {draws} draws");
    }
}

#[test]
fn a_batch_off_screen_draws_no_chunk() {
    let (mut h, art) = renderer(16);
    h.renderer.static_batch(&batch_of(&art, 2_000)).unwrap();
    draw_batched(&mut h, Vec2::new(512.0, 512.0));
    assert!(h.renderer.batch_chunks_drawn().0 > 0);
    // Far to the right: neither the layers that move with the world nor the one at half
    // speed reach the view.
    let img = draw_batched(&mut h, Vec2::new(5_000.0, 512.0));
    assert_eq!(h.renderer.batch_chunks_drawn(), (0, 0));
    let empty = draw_one_by_one_none(&mut h, Vec2::new(5_000.0, 512.0));
    assert_eq!(img.2, empty.2, "nothing of the batch is drawn");
}

fn draw_one_by_one_none(h: &mut Headless, camera: Vec2) -> (u32, u32, Vec<u8>) {
    let mut f = h.renderer.begin_frame();
    f.camera(camera);
    lamp(&mut f);
    h.render();
    h.renderer.read_final()
}

#[test]
fn the_work_of_a_frame_does_not_grow_with_the_batch() {
    // The same density of scenery over 1 and over 10 times the area: the view sees as many
    // chunks, and the frame records no sprite for either.
    let (mut h, art) = renderer(16);
    let spread = |n: usize, side: f32| {
        let mut b = StaticBatch::new();
        for i in 0..n {
            let (s, _) = piece(&art, i);
            let pos = Vec2::new((i as f32 * 0.618_034).fract() * side, (i as f32 * 0.414_213 + 0.37).fract() * 1024.0);
            b.sprite(s, pos).layer(1);
        }
        b
    };
    let small = h.renderer.static_batch(&spread(10_000, 1024.0)).unwrap();
    draw_batched(&mut h, Vec2::new(512.0, 512.0));
    let seen_small = h.renderer.batch_chunks_drawn();
    h.renderer.remove_batch(small);
    h.renderer.static_batch(&spread(100_000, 10_240.0)).unwrap();
    draw_batched(&mut h, Vec2::new(512.0, 512.0));
    assert_eq!(h.renderer.batch_chunks_drawn(), seen_small);
}

#[test]
fn batches_are_counted_removed_and_refused_with_a_message() {
    let (mut h, art) = renderer(16);
    let mut one = StaticBatch::new();
    one.sprite(art.rock, Vec2::new(10.0, 10.0));
    let mut ids = Vec::new();
    for _ in 0..MAX_BATCHES {
        ids.push(h.renderer.static_batch(&one).unwrap());
    }
    assert_eq!(h.renderer.batch_count(), MAX_BATCHES);
    let err = h.renderer.static_batch(&one).unwrap_err();
    assert!(err.contains("in use"), "{err}");
    assert!(h.renderer.remove_batch(ids[5]));
    assert!(!h.renderer.remove_batch(ids[5]), "removed already");
    let again = h.renderer.static_batch(&one).unwrap();
    assert_ne!(again, ids[5], "a new batch in the old slot is a new id");
    assert!(!h.renderer.remove_batch(ids[5]), "the old id does not remove the new batch");
    assert_eq!(h.renderer.batch_count(), MAX_BATCHES);
    for id in ids.into_iter().chain([again]) {
        h.renderer.remove_batch(id);
    }
    assert_eq!(h.renderer.batch_count(), 0);

    let mut wide = StaticBatch::new();
    wide.sprite(art.rock, Vec2::ZERO);
    wide.sprite(art.rock, Vec2::new(1.0e9, 1.0e9));
    let err = h.renderer.static_batch(&wide).unwrap_err();
    assert!(err.contains("split it"), "{err}");
    let mut nan = StaticBatch::new();
    nan.sprite(art.rock, Vec2::new(f32::NAN, 0.0));
    assert!(h.renderer.static_batch(&nan).is_err());
    // An empty batch is kept and draws nothing.
    let empty = h.renderer.static_batch(&StaticBatch::new()).unwrap();
    draw_batched(&mut h, Vec2::ZERO);
    assert_eq!(h.renderer.batch_chunks_drawn(), (0, 0));
    assert!(h.renderer.remove_batch(empty));
}

#[test]
fn sprites_that_reach_into_view_from_a_chunk_outside_it_are_drawn() {
    // No guard band: the internal image is the view, world x 0 to 320 and y 0 to 180,
    // which touches chunk columns 0 and 1 and chunk row 0 only. Each sprite below stands in
    // a chunk out of view and reaches into it: a long strip by its size, a post turned a
    // quarter by its transform, a thin stalk by its sway in the wind.
    let make = || {
        let cfg = GfxConfig { virtual_size: (320, 180), guard: 0, max_sprites: 16, max_particles: 64, ..Default::default() };
        let mut h = Headless::new(cfg, 1).unwrap();
        let r = &mut h.renderer;
        (r.settings.sky_top, r.settings.sky_bottom) = (Color::BLACK, Color::BLACK);
        r.settings.lighting = false;
        (r.settings.wind, r.settings.gust) = (Vec2::new(1.5, 0.0), 0.0);
        let strip = r.sprite_from_rows(&["s".repeat(256).as_str(); 4], &[('s', 0xc04040)], (255, 0));
        let post = r.sprite_from_rows(&["p".repeat(200).as_str(); 3], &[('p', 0x40c040)], (0, 1));
        let stalk = r.sprite_from_rows(&["t"; 40], &[('t', 0x4040c0)], (150, 39));
        (h, [strip, post, stalk])
    };
    let place = |b: &mut dyn FnMut(Sprite, Vec2, u8), s: [Sprite; 3]| {
        b(s[0], Vec2::new(520.0, 40.0), 0);
        // 200 long, turned to point up from y 380: its top reaches y 180 minus a little.
        b(s[1], Vec2::new(100.0, 375.0), 1);
        b(s[2], Vec2::new(512.0, 120.0), 2);
    };
    fn settle(b: SpriteBuilder<'_>, kind: u8) -> SpriteBuilder<'_> {
        match kind {
            1 => b.rot90(3).layer(1),
            // Still, it stands at x 362; its top row sways 90 pixels left, into the view.
            // On a layer of its own, so that the strip's reach does not cover for its sway.
            2 => b.sway(-60.0).layer(2),
            _ => b,
        }
    }
    let camera = Vec2::new(160.0, 90.0);

    let (mut one, art) = make();
    let mut f = one.renderer.begin_frame();
    f.camera(camera);
    place(&mut |s, p, k| { settle(f.sprite(s, p), k); }, art);
    one.render();
    let a = one.renderer.read_final();

    let (mut many, art) = make();
    let mut batch = StaticBatch::new();
    place(&mut |s, p, k| { settle(batch.sprite(s, p), k); }, art);
    many.renderer.static_batch(&batch).unwrap();
    let b = draw_batched(&mut many, camera);

    let colour = |img: &(u32, u32, Vec<u8>), c: [u8; 3]| img.2.chunks(4).filter(|p| p[..3] == c).count();
    for (c, what) in [([0xc0, 0x40, 0x40], "strip"), ([0x40, 0xc0, 0x40], "post"), ([0x40, 0x40, 0xc0], "stalk")] {
        assert!(colour(&a, c) > 0, "the {what} reaches into the view");
        assert_eq!(colour(&a, c), colour(&b, c), "the batch draws as much of the {what}");
    }
    assert_eq!(a.2, b.2);
}
