#![cfg_attr(not(feature = "debug-overlay"), allow(dead_code))]

#[cfg(feature = "debug-overlay")]
use voidlith::gfx::frame::FONT;
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::font::FontId;

fn small() -> GfxConfig {
    GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() }
}

type Image = (u32, u32, Vec<u8>);

fn at(img: &Image, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn put(img: &mut Image, x: u32, y: u32, rgb: [u8; 3]) {
    let i = ((y * img.0 + x) * 4) as usize;
    img.2[i..i + 3].copy_from_slice(&rgb);
}

fn with_palette(scale: u32) -> Headless {
    let mut h = Headless::new(small(), scale).unwrap();
    h.renderer.set_palette(Some(Palette::from_hex(&[0x000000, 0xffffff])));
    h.renderer.begin_frame().camera(Vec2::ZERO);
    h.render();
    h
}

#[cfg(feature = "debug-overlay")]
#[test]
fn rectangles_and_text_reach_the_window_with_exact_colours() {
    let red = [200, 40, 40];
    let teal = [30, 160, 220];
    for (scale, debug_scale) in [(10, 1), (20, 2)] {
        let mut h = with_palette(scale);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::ZERO);
        assert_eq!(f.window_size(), UVec2::new(64 * scale, 36 * scale));
        assert_eq!(f.debug_scale(), debug_scale);
        f.debug_rect(Vec2::new(8.0, 8.0), Vec2::new(24.0, 12.0), Color::rgb8(red[0], red[1], red[2]));
        let width = f.debug_text(FontId::BUILTIN, Vec2::new(8.0, 30.0), "A", Color::rgb8(teal[0], teal[1], teal[2]));
        assert_eq!(width, 4.0 * debug_scale as f32);
        h.render();
        let drawn = h.read_output();

        let mut h = with_palette(scale);
        h.renderer.begin_frame().camera(Vec2::ZERO);
        h.render();
        let mut want = h.read_output();
        for y in 8..20 {
            for x in 8..32 {
                put(&mut want, x, y, red);
            }
        }
        let rows = FONT[('A' as usize) - 32];
        let s = debug_scale;
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..3 {
                if bits >> (2 - col) & 1 == 1 {
                    for dy in 0..s {
                        for dx in 0..s {
                            put(&mut want, 8 + col * s + dx, 30 + row as u32 * s + dy, teal);
                        }
                    }
                }
            }
        }
        assert!(drawn.2 == want.2, "scale {debug_scale}: the layer's pixels differ from the expected image");
        assert_eq!(at(&drawn, 9, 9), red);
    }
}

#[cfg(feature = "debug-overlay")]
#[test]
fn every_srgb_level_survives_the_layer_unchanged() {
    let mut h = with_palette(20);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::ZERO);
    for v in 0..=255u32 {
        f.debug_rect(Vec2::new(v as f32 * 4.0, 100.0), Vec2::new(4.0, 4.0), Color::rgb8(v as u8, 255 - v as u8, (v / 2) as u8));
    }
    h.render();
    let img = h.read_output();
    for v in 0..=255u32 {
        assert_eq!(at(&img, v * 4 + 1, 101), [v as u8, 255 - v as u8, (v / 2) as u8], "level {v}");
    }
}

#[cfg(feature = "debug-overlay")]
#[test]
fn the_layer_is_timed_only_on_frames_that_draw_on_it() {
    let mut h = Headless::new(small(), 10).unwrap();
    h.renderer.settings.gpu_timings = true;
    let draw = |h: &mut Headless, on: bool| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::ZERO);
        if on {
            f.debug_rect(Vec2::ZERO, Vec2::new(600.0, 300.0), Color::WHITE);
        }
        h.render();
    };
    for _ in 0..6 {
        draw(&mut h, false);
    }
    h.renderer.flush_gpu_times();
    let t = &h.renderer.gpu_times;
    assert_eq!(t.passes().last().map(|p| p.name), Some("debug"));
    assert_eq!(t.passes().last().unwrap().mean_ms, 0.0, "an empty layer took a timer slot");
    if !t.supported() {
        return;
    }
    for _ in 0..6 {
        draw(&mut h, true);
    }
    h.renderer.flush_gpu_times();
    assert!(h.renderer.gpu_times.passes().last().unwrap().mean_ms > 0.0, "a drawn layer was not timed");
}

#[cfg(feature = "debug-overlay")]
#[test]
fn debug_instances_past_the_list_are_counted_not_grown() {
    let mut h = Headless::new(GfxConfig { max_debug: 4, ..small() }, 10).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::ZERO);
    for i in 0..6 {
        f.debug_rect(Vec2::new(i as f32 * 8.0, 0.0), Vec2::new(4.0, 4.0), Color::WHITE);
    }
    f.debug_text(FontId::BUILTIN, Vec2::new(0.0, 20.0), "ABC", Color::WHITE);
    h.render();
    assert_eq!(h.renderer.dropped(), 5, "two rectangles and three glyphs found no room");
}

#[cfg(not(feature = "debug-overlay"))]
#[test]
fn without_the_feature_the_calls_compile_and_draw_nothing() {
    let mut h = with_palette(10);
    h.renderer.begin_frame().camera(Vec2::ZERO);
    h.render();
    let before = h.read_output();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::ZERO);
    f.debug_rect(Vec2::new(8.0, 8.0), Vec2::new(24.0, 12.0), Color::WHITE);
    assert_eq!(f.debug_text(FontId::BUILTIN, Vec2::new(8.0, 30.0), "A", Color::WHITE), 0.0);
    h.render();
    assert!(h.read_output().2 == before.2);
    assert_eq!(h.renderer.dropped(), 0);
}

/// A label anchored in the world is drawn where the anchor is in the window, as text drawn
/// there is, also after the camera moved; and a frame holds more boxes than the four the
/// actor inspector needs, one for each object the Object Editor shows (SPEC 18.7).
#[cfg(feature = "debug-overlay")]
#[test]
fn labels_and_boxes_in_the_world_follow_the_camera() {
    let teal = Color::rgb8(30, 160, 220);
    let window_of = |h: &Headless, at: Vec2| {
        let origin = h.renderer.window_to_world(Vec2::ZERO);
        (at - origin) / (h.renderer.window_to_world(Vec2::ONE) - origin)
    };
    let mut h = with_palette(10);
    let camera = Vec2::new(5.0, -3.0);
    h.renderer.begin_frame().camera(camera);
    h.render();
    let anchor = Vec2::new(20.0, 10.0);
    let offset = Vec2::new(2.0, -9.0);
    let mut f = h.renderer.begin_frame();
    f.camera(camera);
    f.debug_label(FontId::BUILTIN, anchor, offset, "spawn", teal);
    for i in 0..12 {
        let at = Vec2::new(-20.0 + 3.0 * i as f32, 0.0);
        f.debug_box(at, at + Vec2::ONE, teal);
    }
    h.render();
    let drawn = h.read_output();

    let at = window_of(&h, anchor).round() + offset;
    let mut f = h.renderer.begin_frame();
    f.camera(camera);
    f.debug_text(FontId::BUILTIN, at, "spawn", teal);
    h.render();
    let text = h.read_output();
    let teal8 = [30, 160, 220];
    let label_pixels = |img: &Image| (0..img.1).flat_map(|y| (0..img.0).map(move |x| (x, y))).filter(|&(x, y)| at.y as u32 <= y && y < at.y as u32 + 60 && at.x as u32 <= x && x < at.x as u32 + 200 && self::at(img, x, y) == teal8).count();
    assert!(label_pixels(&text) > 20, "the text drew");
    assert_eq!(label_pixels(&drawn), label_pixels(&text), "the label is where the anchor is in the window");
    for i in 0..12 {
        let corner = window_of(&h, Vec2::new(-20.0 + 3.0 * i as f32, 0.0)).round();
        assert_eq!(self::at(&drawn, corner.x as u32 - 1, corner.y as u32 - 1), teal8, "box {i} drew");
    }
}

/// A box past the layer's `MAX_DEBUG_BOXES` is not drawn, and the call says so, so that the
/// Object Editor can count and show the boxes it could not draw.
#[cfg(feature = "debug-overlay")]
#[test]
fn a_box_past_the_most_the_layer_holds_is_not_drawn_and_says_so() {
    let mut h = with_palette(10);
    let mut f = h.renderer.begin_frame();
    let drawn = (0..voidlith::gfx::MAX_DEBUG_BOXES + 3).filter(|_| f.debug_box(Vec2::ZERO, Vec2::ONE, Color::rgb8(30, 160, 220))).count();
    assert_eq!(drawn, voidlith::gfx::MAX_DEBUG_BOXES, "the three past the most were refused");
    h.render();
}
