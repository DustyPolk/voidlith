//! Bitmap fonts (SPEC.md section 8.9): a font cut from a grid image, with
//! proportional widths measured from each glyph's opaque columns, drawn one sprite per glyph,
//! and reloaded from its file while the game runs.

mod common;

use common::assert_golden;
use voidlith::assets::{Assets, decode_png};
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::gfx::font::{FontGrid, FontId};

const SMALL: &str = "assets/fonts/small.png";

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 1024, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

/// The small font, loaded from its file without watching it.
fn small(h: &mut Headless) -> FontId {
    let (w, hgt, rgba) = decode_png(SMALL.as_ref()).unwrap();
    h.renderer.font_from_rgba(w, hgt, &rgba, &FontGrid::ascii(6, 7)).unwrap()
}

#[test]
fn golden_a_loaded_proportional_font_next_to_the_built_in_one() {
    let mut h = renderer(160, 60);
    let font = small(&mut h);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(80.0, 30.0));
    f.text_in(font, Vec2::new(4.0, 4.0), "The quick brown fox jumps");
    f.text_in(font, Vec2::new(4.0, 13.0), "over 12 lazy dogs? {yes}\nWAVY: gjpqy, \"$5\" & 100%");
    f.text_in(font, Vec2::new(4.0, 34.0), "Tinted and emissive").tint(Color::hex(0xffc040)).emissive(0.5);
    f.text(Vec2::new(4.0, 46.0), "BUILT-IN 3X5: the quick fox", Color::WHITE, 0);
    h.render();
    let (w, hgt, px) = h.renderer.read_final();
    assert_golden("tests/golden/fonts.png", w, hgt, &px);
}

#[test]
fn a_string_is_as_wide_as_its_glyphs_opaque_columns_and_the_gaps_between() {
    let mut h = renderer(64, 36);
    let font = small(&mut h);
    let small = h.renderer.font(font);
    // H, e and o are 4 columns wide and l is 1: 4 + 4 + 1 + 1 + 4, and a gap of 1 between each two.
    assert_eq!(small.width("Hello"), 18.0);
    assert_eq!(small.width("l"), 1.0);
    assert_eq!(small.width("M"), 5.0);
    // A space advances half a cell, 3 pixels; the widest line is the width.
    assert_eq!(small.width("l l"), 1.0 + 1.0 + 3.0 + 1.0);
    assert_eq!(small.width("Hello\nl"), 18.0);
    assert_eq!(small.width(""), 0.0);
    assert_eq!(small.line_height(), 8.0);
    // A character the font lacks is drawn as its question mark.
    assert_eq!(small.glyph('é'), small.glyph('?'));
    // The built-in font is monospaced: 4 pixels to a character, less the last gap.
    let builtin = h.renderer.font(FontId::BUILTIN);
    assert_eq!(builtin.width("HELLO"), 19.0);
    assert_eq!(builtin.glyph('a'), builtin.glyph('A'), "the built-in font draws lower case as upper case");
    assert_eq!(builtin.line_height(), 6.0);
}

#[test]
fn text_is_one_sprite_per_glyph_and_takes_sprite_effects() {
    let mut h = renderer(64, 36);
    let font = small(&mut h);
    let mut f = h.renderer.begin_frame();
    let before = f.sprite_count();
    let drawn = f.text_in(font, Vec2::ZERO, "a b c").len();
    assert_eq!(drawn, 3, "spaces draw nothing");
    assert_eq!(f.sprite_count(), before + 3);
    // An unlit, tinted line: the glyphs show the tint at full strength.
    f.camera(Vec2::new(32.0, 18.0));
    f.text_in(font, Vec2::new(10.0, 10.0), "HH").tint(Color::hex(0xff0000)).unlit();
    h.render();
    let (w, _, px) = h.renderer.read_final();
    let at = |x: u32, y: u32| &px[((y * w + x) * 4) as usize..][..3];
    assert!(at(10, 10)[0] > 200 && at(10, 10)[1] < 40, "the first H's top-left pixel is red: {:?}", at(10, 10));
    assert!(at(15, 10)[0] > 200, "the second H starts 5 pixels on: {:?}", at(15, 10));
}

#[test]
fn editing_the_font_image_changes_the_text_without_a_restart() {
    let dir = std::path::Path::new("target/test-fonts");
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("small.png");
    std::fs::copy(SMALL, &path).unwrap();

    let mut h = renderer(64, 36);
    let mut assets = Assets::default();
    let font = assets.load_font(&mut h.renderer, &path, FontGrid::ascii(6, 7)).unwrap();
    let draw = |h: &mut Headless| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.text_in(font, Vec2::new(4.0, 4.0), "aaa").unlit();
        h.render();
        h.renderer.read_final().2
    };
    let before = draw(&mut h);
    let sprite = h.renderer.font(font).glyph('a').sprite;
    assert_eq!(h.renderer.font(font).width("aaa"), 4.0 * 3.0 + 2.0);

    // Make `a` a solid block five pixels wide. It is cell 65: column 1, row 4 of 16 a row.
    let (w, hgt, mut rgba) = decode_png(&path).unwrap();
    for y in 4 * 7..4 * 7 + 5 {
        for x in 6..6 + 5 {
            rgba[((y * w + x) * 4) as usize..][..4].copy_from_slice(&[255; 4]);
        }
    }
    save_png(&path, w, hgt, &rgba).unwrap();
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1, "the saved font is reloaded");

    let after = draw(&mut h);
    assert_ne!(before, after, "the text shows the new glyph");
    let reloaded = h.renderer.font(font);
    assert_eq!(reloaded.width("aaa"), 5.0 * 3.0 + 2.0, "and is measured again");
    assert_eq!(reloaded.glyph('a').sprite, sprite, "the glyph keeps its sprite id");
    // The block covers rows 0 to 4 of the glyph, where the old `a` left its top row empty.
    let (fw, _, _) = h.renderer.read_final();
    assert!(after[((4 * fw + 4) * 4) as usize] > 200, "the new top row is drawn");

    // A broken file keeps the font as it was.
    std::fs::write(&path, b"not a png").unwrap();
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0);
    assert_eq!(h.renderer.font(font).width("aaa"), 17.0);
    assert!(!assets.take_errors().is_empty());
}

const FNT: &str = "assets/fonts/small.fnt";

fn line_pixels(h: &mut Headless, font: FontId, text: &str) -> Vec<u8> {
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    f.text_in(font, Vec2::new(4.0, 4.0), text).unlit();
    h.render();
    h.renderer.read_final().2
}

#[test]
fn an_unloaded_font_frees_its_atlas_space_for_the_next() {
    let cfg = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 1024, max_particles: 64, atlas_page_size: 256, atlas_pages: 1, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let mut assets = Assets::default();
    let dir = std::path::Path::new("target/test-fonts/space");
    std::fs::create_dir_all(dir).unwrap();
    let page = dir.join("big.png");
    save_png(&page, 200, 60, &[255; 200 * 60 * 4]).unwrap();
    let chars: String = (0x100u32..0x11e).filter_map(char::from_u32).collect();
    let a = assets.load_font(&mut h.renderer, &page, FontGrid::new(&chars, 20, 20)).unwrap();
    let err = assets.load_font(&mut h.renderer, &page, FontGrid::new(&chars, 20, 20)).unwrap_err();
    assert!(err.contains("atlas is full"), "{err}");
    assert!(assets.unload_font(&mut h.renderer, a));
    let b = assets.load_font(&mut h.renderer, &page, FontGrid::new(&chars, 20, 20)).unwrap();
    assert_eq!(b, a, "the next font takes the freed id");
    assert!(h.renderer.font(b).glyph('\u{100}').sprite.is_some());
    assert!(!assets.unload_font(&mut h.renderer, FontId(77)), "an id that never was");
    assert!(assets.unload_font(&mut h.renderer, b));
    assert!(!assets.unload_font(&mut h.renderer, b), "twice");
}

#[test]
fn text_in_an_unloaded_font_draws_in_the_built_in_one() {
    let mut h = renderer(64, 36);
    let mut assets = Assets::default();
    let font = assets.load_bmfont(&mut h.renderer, FNT).unwrap();
    let loaded = line_pixels(&mut h, font, "Hello");
    let built_in = line_pixels(&mut h, FontId::BUILTIN, "Hello");
    assert_ne!(loaded, built_in);
    assert!(assets.unload_font(&mut h.renderer, font));
    assert_eq!(line_pixels(&mut h, font, "Hello"), built_in, "the unloaded id shows the built-in font");
    assert_eq!(h.renderer.font(font).width("Hello"), h.renderer.font(FontId::BUILTIN).width("Hello"));
}

#[test]
fn the_built_in_fonts_do_not_unload() {
    let mut h = renderer(64, 36);
    let mut assets = Assets::default();
    let small = h.renderer.small_font();
    assert!(!assets.unload_font(&mut h.renderer, FontId::BUILTIN));
    assert!(!assets.unload_font(&mut h.renderer, small));
    assert_eq!(h.renderer.font(small).width("Hello"), 18.0, "the small font is still there");
    let loaded = assets.load_bmfont(&mut h.renderer, FNT).unwrap();
    assert_ne!(loaded, small);
}

#[test]
fn an_unloaded_font_is_no_longer_watched() {
    let dir = std::path::Path::new("target/test-fonts/unwatched");
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("small.png");
    std::fs::copy(SMALL, &path).unwrap();
    let mut h = renderer(64, 36);
    let mut assets = Assets::default();
    let font = assets.load_font(&mut h.renderer, &path, FontGrid::ascii(6, 7)).unwrap();
    assert!(assets.unload_font(&mut h.renderer, font));
    let (w, hgt, mut rgba) = decode_png(&path).unwrap();
    rgba[3] = 255;
    save_png(&path, w, hgt, &rgba).unwrap();
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0);
    assert!(assets.take_errors().is_empty());
}

fn char_record(bytes: &[u8], ch: char) -> usize {
    let mut at = 4;
    while at < bytes.len() {
        let size = u32::from_le_bytes(bytes[at + 1..at + 5].try_into().unwrap()) as usize;
        if bytes[at] == 4 {
            return (at + 5..at + 5 + size).step_by(20).find(|&r| u32::from_le_bytes(bytes[r..r + 4].try_into().unwrap()) == ch as u32).unwrap();
        }
        at += 5 + size;
    }
    panic!("no chars block")
}

#[test]
fn a_binary_font_reloads_when_saved() {
    // Three folders below the project, as `tests/assets/fonts` is: the page name in the file
    // is relative to the file.
    let dir = std::path::Path::new("target/test-fonts/binary_reload");
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("small_bin.fnt");
    let original = std::fs::read("tests/assets/fonts/small_bin.fnt").unwrap();
    std::fs::write(&path, &original).unwrap();

    let mut h = renderer(64, 36);
    let mut assets = Assets::default();
    let font = assets.load_bmfont(&mut h.renderer, &path).unwrap();
    let before = h.renderer.font(font).width("AA");
    let sprite = h.renderer.font(font).glyph('A').sprite;

    let mut wider = original.clone();
    let advance = char_record(&wider, 'A') + 16;
    let now = i16::from_le_bytes([wider[advance], wider[advance + 1]]);
    wider[advance..advance + 2].copy_from_slice(&(now + 2).to_le_bytes());
    std::fs::write(&path, &wider).unwrap();
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1, "the saved binary font is reloaded");
    assert_eq!(h.renderer.font(font).width("AA"), before + 2.0);
    assert_eq!(h.renderer.font(font).glyph('A').sprite, sprite, "the glyph keeps its sprite id");

    std::fs::write(&path, &original[..original.len() - 3]).unwrap();
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0);
    assert_eq!(h.renderer.font(font).width("AA"), before + 2.0, "a cut-off file keeps the font as it was");
    assert!(assets.take_errors().iter().any(|e| e.contains("byte")));
}

#[test]
fn a_font_that_takes_a_freed_id_is_not_the_stores() {
    let dir = std::path::Path::new("target/test-fonts/reused_id");
    std::fs::create_dir_all(dir).unwrap();
    let fnt = dir.join("small.fnt");
    std::fs::copy("assets/fonts/small.fnt", &fnt).unwrap();
    std::fs::copy("assets/fonts/small.png", dir.join("small.png")).unwrap();
    let mut h = renderer(64, 36);
    let mut assets = Assets::default();
    let a = assets.load_bmfont(&mut h.renderer, &fnt).unwrap();
    assert!(assets.unload_font(&mut h.renderer, a));

    let (w, hgt, rgba) = decode_png(SMALL.as_ref()).unwrap();
    let b = h.renderer.font_from_rgba(w, hgt, &rgba, &FontGrid::ascii(6, 7).monospace(9)).unwrap();
    assert_eq!(b, a, "the next font takes the freed id");
    let before = h.renderer.font(b).width("AA");

    let text = std::fs::read_to_string(&fnt).unwrap();
    let wider = text.replace("char id=65 x=6 y=14 width=4 height=7 xoffset=0 yoffset=0 xadvance=5", "char id=65 x=6 y=14 width=4 height=7 xoffset=0 yoffset=0 xadvance=7");
    assert_ne!(wider, text);
    std::fs::write(&fnt, wider).unwrap();
    std::fs::File::options().write(true).open(&fnt).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0, "no watch is left on the id");
    assert_eq!(h.renderer.font(b).width("AA"), before, "the old file's save does not rewrite the new font");
    assert!(!assets.unload_font(&mut h.renderer, b), "the store never loaded it");
    assert_eq!(h.renderer.font(b).width("AA"), before);
}
