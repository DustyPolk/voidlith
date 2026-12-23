//! BMFont files, kerning and text layout (SPEC.md section 8.9): a font
//! read from a `.fnt` file with its kerning pairs, lines that wrap within a width and keep
//! explicit breaks, measured as drawn, and aligned left, centred or right.

mod common;

use common::assert_golden;
use voidlith::assets::{Assets, decode_png};
use voidlith::gfx::font::{cut_bmfont, parse_bmfont};
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::gfx::font::{Align, Font, FontGrid, FontId};

const FNT: &str = "assets/fonts/small.fnt";
const XML: &str = "tests/assets/fonts/small_xml.fnt";
const BIN: &str = "tests/assets/fonts/small_bin.fnt";
const PACKED: &str = "tests/assets/fonts/small_packed.fnt";
const STORY: &str = "To wrap, centre and kern: AVATAR, Type, Yolk, Pity. Fast fox.\nA word too long for its box: Pneumonoultramicroscopicsilicovolcanoconiosis";

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 2048, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

fn fnt(h: &mut Headless) -> FontId {
    Assets::default().load_bmfont(&mut h.renderer, FNT).unwrap()
}

fn lines(font: &Font, text: &str, width: f32) -> Vec<(String, f32)> {
    font.lines(text, Some(width)).map(|(l, w)| (l.to_string(), w)).collect()
}

#[test]
fn golden_wrapped_centred_text_with_kerning_from_a_fnt_file() {
    let mut h = renderer(160, 90);
    let font = fnt(&mut h);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(80.0, 45.0));
    f.text_box(font, Vec2::new(8.0, 4.0), 144.0, Align::Center, STORY);
    f.text_box(font, Vec2::new(8.0, 52.0), 144.0, Align::Right, "Right aligned,\nline by line.").tint(Color::hex(0x80c0ff));
    f.text_box(font, Vec2::new(8.0, 72.0), 144.0, Align::Left, "Left: LT LV LY AT AV AY").tint(Color::hex(0xffc040));
    h.render();
    let (w, hgt, px) = h.renderer.read_final();
    assert_golden("tests/golden/text_layout.png", w, hgt, &px);
}

#[test]
fn lines_wrap_at_spaces_within_the_width_counting_kerning() {
    let mut h = renderer(64, 36);
    let id = fnt(&mut h);
    let font = h.renderer.font(id);
    // "the quick" is 36 pixels; " brown" would reach 64. "brown fox" is exactly 40, but only
    // because `f` and `o` are kerned a pixel closer: without it, `fox` would wrap.
    assert_eq!(lines(font, "the quick brown fox", 40.0), [("the quick".to_string(), 36.0), ("brown fox".to_string(), 40.0)]);
    assert_eq!(font.kern('f', 'o'), -1);
    // Every line fits; where each word fits the box the words come back whole, in order, with
    // the spaces at the breaks dropped, and where one does not it is split, losing nothing.
    let text = "Pack my box with five dozen liquor jugs, then wrap it twice.";
    for width in [20.0, 33.0, 47.0, 80.0, 1000.0] {
        let got = lines(font, text, width);
        assert!(got.iter().all(|(l, w)| *w <= width || !l.contains(' ')), "a line past {width}: {got:?}");
        assert!(got.iter().all(|(l, w)| *w == font.width(l)), "each width is the line's measured width");
        let joined: String = got.iter().map(|(l, _)| l.replace(' ', "")).collect();
        assert_eq!(joined, text.replace(' ', ""), "nothing is lost at {width}");
        if text.split(' ').all(|word| font.width(word) <= width) {
            let words: Vec<&str> = got.iter().flat_map(|(l, _)| l.split(' ')).collect();
            assert_eq!(words, text.split(' ').collect::<Vec<_>>(), "where every word fits, none is split, at {width}");
        }
        assert_eq!(font.measure(text, Some(width)), Vec2::new(got.iter().map(|g| g.1).fold(0.0, f32::max), got.len() as f32 * 8.0));
    }
    assert_eq!(lines(font, text, 1000.0).len(), 1);
    // A word wider than the box is split where it reaches the edge, and nothing is lost.
    let long = lines(font, "abcdefghijklmnopqrstuvwxyz", 20.0);
    assert!(long.len() > 3 && long.iter().all(|(_, w)| *w <= 20.0), "{long:?}");
    assert_eq!(long.iter().map(|l| l.0.as_str()).collect::<String>(), "abcdefghijklmnopqrstuvwxyz");
}

#[test]
fn explicit_line_breaks_are_kept() {
    let mut h = renderer(64, 36);
    let id = fnt(&mut h);
    let font = h.renderer.font(id);
    let got: Vec<&str> = font.lines("one\n\ntwo three", Some(1000.0)).map(|l| l.0).collect();
    assert_eq!(got, ["one", "", "two three"]);
    assert_eq!(font.lines("end\n", None).count(), 2, "a break at the end starts an empty last line");
    assert_eq!(font.measure("one\n\ntwo", None).y, 24.0);
    assert_eq!(font.measure("", None), Vec2::new(0.0, 8.0));
    // A box narrower than a word still keeps the explicit break between the words.
    assert_eq!(font.lines("ab\ncd", Some(1.0)).map(|l| l.0).collect::<Vec<_>>(), ["a", "b", "c", "d"]);
}

#[test]
fn kerning_pairs_move_the_pen() {
    let mut h = renderer(64, 36);
    let id = fnt(&mut h);
    let font = h.renderer.font(id);
    // T is 3 wide and advances 4; o follows a pixel closer, so "To" ends at 3 + 4 = 7, not 8.
    assert_eq!(font.kern('T', 'o'), -1);
    assert_eq!(font.kern('o', 'T'), 0);
    assert_eq!(font.width("To"), 7.0);
    assert_eq!(font.width("Tl"), 5.0, "T and l are not a pair");
}

#[test]
fn the_built_in_small_font_is_the_fnt_font() {
    let mut h = renderer(64, 36);
    let from_file = fnt(&mut h);
    let small = h.renderer.small_font();
    assert_eq!(h.renderer.small_font(), small, "asking again gives the same font");
    assert_ne!(small, FontId::BUILTIN);
    let (a, b) = (h.renderer.font(small).clone(), h.renderer.font(from_file).clone());
    for c in FontGrid::ASCII.chars() {
        let (ga, gb) = (a.glyph(c), b.glyph(c));
        assert_eq!((ga.offset, ga.width, ga.advance), (gb.offset, gb.width, gb.advance), "{c:?}");
        for d in FontGrid::ASCII.chars() {
            assert_eq!(a.kern(c, d), b.kern(c, d), "{c:?}{d:?}");
        }
    }
    assert_eq!(a.line_height(), b.line_height());
}

#[test]
fn boxes_align_left_centre_and_right() {
    // White, unlit text on black: the lit columns show where each line sits.
    let lit = |align: Align, text: &str| {
        let mut h = renderer(64, 36);
        let font = h.renderer.small_font();
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.text_box(font, Vec2::new(10.0, 10.0), 40.0, align, text).unlit();
        h.render();
        let (w, hgt, px) = h.renderer.read_final();
        let cols: Vec<u32> = (0..w).filter(|&x| (0..hgt).any(|y| px[((y * w + x) * 4) as usize] > 128)).collect();
        (cols[0], *cols.last().unwrap())
    };
    // "Hi" is 6 pixels: H 4, a gap, i 1.
    assert_eq!(lit(Align::Left, "Hi"), (10, 15));
    assert_eq!(lit(Align::Right, "Hi"), (44, 49), "the last column is the box's last, 10 + 40 - 1");
    assert_eq!(lit(Align::Center, "Hi"), (27, 32), "17 pixels on each side");
}

#[test]
fn a_broken_fnt_file_is_an_error_not_a_crash() {
    let mut h = renderer(64, 36);
    for (text, says) in [
        ("info face=x", "lineHeight"),
        ("common lineHeight=8\nchar id=65 x=0 y=0 width=4 height=7 xadvance=5", "page"),
        ("common lineHeight=8\npage id=0 file=\"a.png\"\nchar id=65 x=200 y=0 width=4 height=7 xadvance=5", "outside"),
        ("common lineHeight=eight", "whole number"),
    ] {
        let err = h.renderer.font_from_bmfont(text.as_bytes(), &[(8, 8, vec![0; 256])]).unwrap_err();
        assert!(err.contains(says), "{text:?} gave {err:?}");
    }
}

fn paragraph(path: &str, tint: Option<Color>) -> (u32, u32, Vec<u8>) {
    let mut h = renderer(160, 60);
    let font = Assets::default().load_bmfont(&mut h.renderer, path).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(80.0, 30.0));
    let text = f.text_box(font, Vec2::new(8.0, 4.0), 144.0, Align::Center, STORY);
    if let Some(tint) = tint {
        text.tint(tint);
    }
    h.render();
    h.renderer.read_final()
}

fn save_stacked(path: &str, pictures: &[&(u32, u32, Vec<u8>)]) {
    let w = pictures[0].0;
    let px: Vec<u8> = pictures.iter().flat_map(|p| p.2.iter().copied()).collect();
    save_png(path, w, pictures.iter().map(|p| p.1).sum(), &px).unwrap();
}

#[test]
fn the_three_bmfont_forms_load_to_the_same_font() {
    let mut h = renderer(64, 36);
    let mut assets = Assets::default();
    let text = assets.load_bmfont(&mut h.renderer, FNT).unwrap();
    let ids: Vec<FontId> = [XML, BIN].iter().map(|p| assets.load_bmfont(&mut h.renderer, p).unwrap()).collect();
    let want = h.renderer.font(text).clone();
    for (id, form) in ids.into_iter().zip(["xml", "binary"]) {
        let got = h.renderer.font(id);
        assert_eq!(got.line_height(), want.line_height(), "{form}");
        for c in FontGrid::ASCII.chars().chain(['\u{e9}', '\u{540d}']) {
            let (a, b) = (want.glyph(c), got.glyph(c));
            assert_eq!((a.offset, a.width, a.advance, a.sprite.is_some()), (b.offset, b.width, b.advance, b.sprite.is_some()), "{form} {c:?}");
            for d in FontGrid::ASCII.chars() {
                assert_eq!(want.kern(c, d), got.kern(c, d), "{form} {c:?}{d:?}");
            }
        }
    }
    let reference = paragraph(FNT, None);
    let (xml, bin) = (paragraph(XML, None), paragraph(BIN, None));
    assert!(reference.2.iter().any(|&b| b > 128), "the paragraph is drawn");
    assert_eq!(xml.2, reference.2, "the XML form draws the same pixels");
    assert_eq!(bin.2, reference.2, "the binary form draws the same pixels");
    save_stacked("target/shots/80c/forms.png", &[&reference, &xml, &bin]);
}

#[test]
fn a_packed_font_cuts_each_glyph_from_its_channel() {
    let (text, packed) = (parse_bmfont(&std::fs::read(FNT).unwrap()).unwrap(), parse_bmfont(&std::fs::read(PACKED).unwrap()).unwrap());
    assert!(packed.channels.packed);
    let chnls: std::collections::BTreeSet<u8> = packed.chars.iter().map(|c| c.chnl).collect();
    assert_eq!(chnls.into_iter().collect::<Vec<_>>(), [1, 2, 4, 8], "the glyphs are spread over all four channels");
    let page = |dir: &str, name: &str| {
        let (w, hgt, rgba) = decode_png(format!("{dir}/{name}").as_ref()).unwrap();
        vec![(w, hgt, rgba)]
    };
    let from_text = cut_bmfont(&text, &page("assets/fonts", "small.png")).unwrap();
    let from_packed = cut_bmfont(&packed, &page("tests/assets/fonts", "small_packed.png")).unwrap();
    assert_eq!(from_text.len(), from_packed.len());
    for (a, b) in from_text.iter().zip(&from_packed) {
        assert_eq!((a.ch, a.w, a.h, a.offset, a.advance), (b.ch, b.w, b.h, b.offset, b.advance));
        let alphas = |g: &voidlith::gfx::font::GlyphImage| g.rgba.chunks_exact(4).map(|p| p[3]).collect::<Vec<_>>();
        assert_eq!(alphas(a), alphas(b), "{:?} has the same shape from its channel", a.ch);
        assert!(b.rgba.chunks_exact(4).all(|p| p[..3] == [255; 3]), "{:?} is white", a.ch);
    }

    let gold = Some(Color::hex(0xffc040));
    let (want, got) = (paragraph(FNT, gold), paragraph(PACKED, gold));
    assert_eq!(got.2, want.2, "the packed font draws the text form's pixels");
    let (w, hgt, px) = &got;
    let lit: Vec<&[u8]> = px.chunks_exact(4).filter(|p| p[..3] != [0; 3]).collect();
    assert!(lit.len() > 100 && lit.iter().all(|p| p[0] > 100 && p[2] < p[0]), "every glyph pixel is gold, none is a stray channel colour");
    save_png("target/shots/80c/packed.png", *w, *hgt, px).unwrap();
}

#[test]
#[ignore = "measures; run with --release --ignored --nocapture"]
fn measure_bmfont_forms() {
    let pages = [decode_png("assets/fonts/small.png".as_ref()).unwrap()];
    let time = |path: &str| {
        let bytes = std::fs::read(path).unwrap();
        let start = std::time::Instant::now();
        for _ in 0..2000 {
            let bm = parse_bmfont(&bytes).unwrap();
            std::hint::black_box(cut_bmfont(&bm, &pages).unwrap());
        }
        start.elapsed().as_secs_f64() * 1e6 / 2000.0
    };
    let (text, xml, bin) = (time(FNT), time(XML), time(BIN));
    println!("bmfont: text {text:.1} xml {xml:.1} binary {bin:.1}");
}
