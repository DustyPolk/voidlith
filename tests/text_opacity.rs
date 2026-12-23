use voidlith::gfx::font::Align;
use voidlith::gfx::rich_text::RichTextStyle;
use voidlith::headless::Headless;
use voidlith::prelude::*;

const TEXT: &str = "FADE OUT NOW";

fn headless(snap: bool) -> Headless {
    let cfg = GfxConfig { virtual_size: (128, 32), guard: 8, max_sprites: 2048, max_overlay: 2048, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.settings.pixel_snap = snap;
    h
}

fn ink(w: u32, hgt: u32, px: &[u8], rows: std::ops::Range<u32>) -> usize {
    let mut n = 0;
    for y in rows.start..rows.end.min(hgt) {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            if px[i] > 16 || px[i + 1] > 16 || px[i + 2] > 16 {
                n += 1;
            }
        }
    }
    n
}

fn world(h: &mut Headless, draw: impl FnOnce(&mut Frame)) -> usize {
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(64.0, 16.0));
    draw(&mut f);
    h.render();
    let (w, hgt, px) = h.renderer.read_final();
    ink(w, hgt, &px, 0..hgt)
}

fn overlay(h: &mut Headless, draw: impl FnOnce(&mut Frame)) -> usize {
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(64.0, 16.0));
    draw(&mut f);
    h.render();
    let (w, hgt, px) = h.read_output();
    ink(w, hgt, &px, 0..hgt)
}

fn half(full: usize, got: usize, what: &str) {
    assert!(full > 40, "{what}: full ink {full}");
    let ratio = got as f32 / full as f32;
    assert!((0.35..=0.65).contains(&ratio), "{what}: {got} of {full} is {ratio}");
}

#[test]
fn plain_text_fades_at_100_50_and_0_percent() {
    let mut h = headless(true);
    let font = h.renderer.small_font();
    let mut at = |a: f32| world(&mut h, |f| drop(f.text_in(font, Vec2::new(8.0, 12.0), TEXT).unlit().opacity(a)));
    let (full, mid, none) = (at(1.0), at(0.5), at(0.0));
    half(full, mid, "plain");
    assert_eq!(none, 0);
}

#[test]
fn rich_text_fades_like_sprites() {
    let mut h = headless(true);
    let font = h.renderer.small_font();
    let mut rich = |a: f32| {
        world(&mut h, |f| f.rich_text_box(font, Vec2::new(8.0, 12.0), 112.0, Align::Left, "{color:#ffffff}FADE{/} {wave}OUT{/} NOW", RichTextStyle::new().unlit().opacity(a)))
    };
    let (full, mid) = (rich(1.0), rich(0.5));
    half(full, mid, "rich");
    let mut plain = |a: f32| world(&mut h, |f| drop(f.text_in(font, Vec2::new(8.0, 12.0), "FADE OUT NOW").unlit().opacity(a)));
    assert!(plain(0.0) == 0);
}

#[test]
fn rich_text_icons_fade_with_their_line() {
    let mut h = headless(true);
    let font = h.renderer.small_font();
    let icon = h.renderer.sprite_from_rgba(8, 8, &[255u8; 8 * 8 * 4], (0, 0));
    h.renderer.register_icon("block", icon).unwrap();
    let mut at = |a: f32| world(&mut h, |f| f.rich_text_box(font, Vec2::new(8.0, 12.0), 112.0, Align::Left, "{icon:block}{icon:block}{icon:block}", RichTextStyle::new().unlit().opacity(a)));
    let (full, mid, none) = (at(1.0), at(0.5), at(0.0));
    assert_eq!(full, 3 * 64);
    half(full, mid, "icons");
    assert_eq!(none, 0);
}

#[test]
fn overlay_text_fades_with_pixel_snap_on() {
    let mut h = headless(true);
    let font = h.renderer.small_font();
    let mut at = |a: f32| overlay(&mut h, |f| f.ui_rich_text_box(font, Vec2::new(8.0, 12.0), 112.0, Align::Left, TEXT, RichTextStyle::new().opacity(a)));
    let (full, mid, none) = (at(1.0), at(0.5), at(0.0));
    half(full, mid, "overlay snap");
    assert_eq!(none, 0);
    assert_eq!(at(0.5), mid, "the dither is stable from frame to frame");
}

#[test]
fn outlined_overlay_text_fades() {
    let mut h = headless(false);
    let font = h.renderer.small_font();
    let mut at = |a: f32| overlay(&mut h, |f| f.ui_rich_text_box(font, Vec2::new(8.0, 12.0), 112.0, Align::Left, TEXT, RichTextStyle::new().outline(Color::hex(0xff0000)).opacity(a)));
    let (full, q, mid, three) = (at(1.0), at(0.25), at(0.5), at(0.75));
    assert!(q < mid && mid < three && three < full, "{q} {mid} {three} {full}");
    half(full, mid, "outlined overlay");
}

#[test]
fn opacity_zero_draws_no_glyph() {
    let mut h = headless(true);
    let font = h.renderer.small_font();
    let style = RichTextStyle::new().outline(Color::hex(0xff0000)).opacity(0.0);
    assert_eq!(overlay(&mut h, |f| f.ui_rich_text_box(font, Vec2::new(8.0, 12.0), 112.0, Align::Left, TEXT, style)), 0);
    assert_eq!(world(&mut h, |f| f.rich_text_box(font, Vec2::new(8.0, 12.0), 112.0, Align::Left, TEXT, style.unlit())), 0);
    assert_eq!(RichTextStyle::new().opacity(2.0).opacity, 255);
    assert_eq!(RichTextStyle::new().opacity, 255);
}

#[test]
fn overlay_dither_stays_put_when_the_camera_moves() {
    let mut h = headless(true);
    let font = h.renderer.small_font();
    let mut shot = |cam: Vec2| {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.ui_rich_text_box(font, Vec2::new(8.0, 12.0), 112.0, Align::Left, TEXT, RichTextStyle::new().opacity(0.5));
        h.render();
        h.read_output().2
    };
    assert!(shot(Vec2::new(64.0, 16.0)) == shot(Vec2::new(71.0, 19.0)), "UI text does not shimmer as the camera moves");
}

#[test]
fn overlay_text_blends_when_pixel_snap_is_off() {
    let mut h = headless(false);
    let font = h.renderer.small_font();
    let mut brightest = |a: f32| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(64.0, 16.0));
        f.ui_rich_text_box(font, Vec2::new(8.0, 12.0), 112.0, Align::Left, TEXT, RichTextStyle::new().opacity(a));
        h.render();
        let (w, hgt, px) = h.read_output();
        let top = px.chunks(4).map(|p| p[0]).max().unwrap();
        (ink(w, hgt, &px, 0..hgt), top)
    };
    let ((full, full_top), (mid, mid_top)) = (brightest(1.0), brightest(0.5));
    assert_eq!(full_top, 255);
    assert!((150..=200).contains(&mid_top), "the glyphs are blended with the black behind them, not dithered: {mid_top}");
    assert!(mid as f32 > full as f32 * 0.9, "every glyph pixel is still drawn: {mid} of {full}");
    assert_eq!(brightest(0.0).0, 0);
}

#[test]
fn three_lines_at_100_50_and_0_percent() {
    let mut h = headless(true);
    let font = h.renderer.small_font();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(64.0, 16.0));
    for (row, a) in [(0.0, 1.0), (1.0, 0.5), (2.0, 0.0)] {
        f.rich_text_box(font, Vec2::new(8.0, 1.0 + row * 10.0), 112.0, Align::Left, TEXT, RichTextStyle::new().unlit().outline(Color::hex(0xff0000)).opacity(a));
    }
    h.render();
    h.save_final("target/shots/83a/three_lines.png").unwrap();
    let (w, hgt, px) = h.renderer.read_final();
    let (full, mid, none) = (ink(w, hgt, &px, 0..10), ink(w, hgt, &px, 10..20), ink(w, hgt, &px, 20..32));
    half(full, mid, "the middle line");
    assert_eq!(none, 0, "the bottom line draws nothing");
}
