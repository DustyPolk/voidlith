//! Palettes read from every file kind SPEC 17.1 lists: `.hex`, `.gpl`, a
//! PNG strip and an Aseprite file's own palette, with the ramps each can declare.
//!
//! Every fixture holds the eight colours of `tests/assets/palette.hex` in its order, with the
//! same two ramps: `palette.gpl` in `# ramp` comments, `palette_ramps.png` as rows of 8x8 cells
//! (`palette_strips.py` writes the PNGs), and the two Aseprite files in the sprite's user data.
//! `palette.aseprite` has an opaque palette, which Aseprite saves in the old palette chunk;
//! `palette_alpha.aseprite` has a transparent first entry, which makes Aseprite save the new
//! palette chunk, and a line of text before its ramps.

use voidlith::assets::{Assets, load_aseprite};
use voidlith::headless::Headless;
use voidlith::prelude::*;
use std::collections::HashSet;
use std::path::Path;

const COLOURS: [u32; 8] = [0x1a0f14, 0x5c2a2a, 0xa8503a, 0xe89a5c, 0x10182c, 0x2c4470, 0x5a8cc0, 0xf0f0e0];

fn reference() -> Palette {
    Palette::load("tests/assets/palette.hex").unwrap()
}

#[test]
fn the_hex_reference_declares_two_ramps() {
    let p = reference();
    assert_eq!(p.colors, Palette::from_hex(&COLOURS).colors);
    assert_eq!(p.ramps(), &[vec![0, 1, 2, 3], vec![4, 5, 6]]);
}

#[test]
fn a_gpl_palette_equals_the_hex_one() {
    assert_eq!(Palette::load("tests/assets/palette.gpl").unwrap(), reference());
}

#[test]
fn a_png_with_rows_of_cells_has_a_ramp_per_row() {
    assert_eq!(Palette::load("tests/assets/palette_ramps.png").unwrap(), reference());
}

#[test]
fn a_one_row_png_strip_lists_colours_and_guesses_ramps() {
    let strip = Palette::load("tests/assets/palette_strip.png").unwrap();
    assert_eq!(strip, Palette::from_hex(&COLOURS));
    assert_eq!(strip, Palette::from_hex_file(&COLOURS.map(|c| format!("{c:06x}")).join("\n")).unwrap());
}

#[test]
fn an_aseprite_palette_equals_the_hex_one() {
    assert_eq!(Palette::load("tests/assets/palette.aseprite").unwrap(), reference());
}

#[test]
fn an_aseprite_palette_with_a_transparent_entry_leaves_it_out() {
    assert_eq!(Palette::load("tests/assets/palette_alpha.aseprite").unwrap(), reference());
}

#[test]
fn an_rgba_gpl_leaves_out_transparent_colours() {
    let text = "GIMP Palette\nChannels: RGBA\n#\n  0   0   0   0\tclear\n 26  15  20 255\tshadow\n240 240 224 128\tpaper\n";
    assert_eq!(Palette::from_gpl(text).unwrap(), Palette::from_hex(&[0x1a0f14, 0xf0f0e0]));
}

#[test]
fn bad_palette_files_say_what_is_wrong() {
    let err = Palette::load("tests/assets/chord.wav").unwrap_err();
    assert!(err.contains("chord.wav") && err.contains(".gpl"), "{err}");
    assert!(Palette::from_gpl("JASC-PAL\n0100\n").unwrap_err().contains("GIMP Palette"));
    assert!(Palette::from_gpl("GIMP Palette\n12 34\n").unwrap_err().contains("not a colour"));
    assert!(Palette::from_gpl("GIMP Palette\n# ramp 123456\n12 34 56\n").is_ok(), "a ramp colour joins the palette");
    assert!(Palette::from_gpl("GIMP Palette\n# ramp 12345g\n").unwrap_err().contains("not a hex colour"));
    let err = Palette::load("tests/assets/missing.gpl").unwrap_err();
    assert!(err.contains("missing.gpl"), "{err}");
}

fn small() -> GfxConfig {
    GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() }
}

/// A row of grey blocks from dark to light under a warm point light, with the palette set.
fn lamps(h: &mut Headless) -> (u32, u32, Vec<u8>) {
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.1, 0.1, 0.12);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    for i in 0..8 {
        let v = 40 + i * 30;
        f.sprite(Sprite::WHITE, Vec2::new(4.0 + i as f32 * 7.5, 18.0)).scale(6.0, 24.0).tint(Color::rgb8(v, v, v));
    }
    f.light(Light::point(Vec2::new(20.0, 10.0), 40.0).color(Color::rgb8(255, 180, 110)));
    h.render();
    h.renderer.read_final()
}

fn only_palette_colours(img: &(u32, u32, Vec<u8>), palette: &Palette) {
    let allowed: HashSet<[u8; 3]> = palette.colors.iter().map(|c| c.to_rgb8()).collect();
    let stray: HashSet<[u8; 3]> = img.2.as_chunks::<4>().0.iter().map(|p| [p[0], p[1], p[2]]).filter(|p| !allowed.contains(p)).collect();
    assert!(stray.is_empty(), "colours outside the palette: {stray:?}");
}

/// Makes sure a file just written counts as changed even when the clock did not move.
fn touch(path: &Path, seconds_ahead: u64) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds_ahead);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

#[test]
fn a_loaded_palette_is_set_and_reloads_when_saved() {
    let out = Path::new("target/shots/74d");
    std::fs::create_dir_all(out).unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("palette_files");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("lamps.gpl");
    std::fs::copy("tests/assets/palette.gpl", &path).unwrap();

    let mut h = Headless::new(small(), 4).unwrap();
    let mut assets = Assets::default();
    assets.load_palette(&mut h.renderer, &path).unwrap();
    assert_eq!(h.renderer.palette(), Some(&reference()));
    let before = lamps(&mut h);
    h.save_final(out.join("from_gpl.png")).unwrap();
    only_palette_colours(&before, &reference());

    // Saved with four cold colours: the next reload sets them.
    let cold = "GIMP Palette\n# ramp 10182c 2c4470 5a8cc0 f0f0e0\n16 24 44\n44 68 112\n90 140 192\n240 240 224\n";
    std::fs::write(&path, cold).unwrap();
    touch(&path, 2);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1, "{:?}", assets.take_errors());
    let cold = Palette::from_gpl(cold).unwrap();
    assert_eq!(h.renderer.palette(), Some(&cold));
    let after = lamps(&mut h);
    h.save_final(out.join("reloaded.png")).unwrap();
    only_palette_colours(&after, &cold);
    assert_ne!(before.2, after.2);

    // A palette the game sets itself is not replaced by the next save of the file.
    let own = Palette::from_hex(&[0x000000, 0xffffff]);
    h.renderer.set_palette(Some(own.clone()));
    std::fs::copy("tests/assets/palette.gpl", &path).unwrap();
    touch(&path, 4);
    assets.reload_changed(&mut h.renderer, &mut h.world);
    assert_eq!(h.renderer.palette(), Some(&own));

    // A broken save keeps the palette and reports why.
    assets.load_palette(&mut h.renderer, &path).unwrap();
    std::fs::write(&path, "GIMP Palette\n12 34\n").unwrap();
    touch(&path, 6);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0);
    assert_eq!(h.renderer.palette(), Some(&reference()));
    assert!(assets.take_errors().iter().any(|e| e.contains("lamps.gpl") && e.contains("not a colour")));
}

#[test]
fn a_sprite_whose_palette_has_a_transparent_entry_and_sprite_data_loads() {
    // asefile alone refuses this file: the sprite's user data follows the new palette chunk.
    let mut h = Headless::new(small(), 1).unwrap();
    let sheet = load_aseprite(&mut h.renderer, "tests/assets/palette_alpha.aseprite", voidlith::assets::Pivot::TopLeft).unwrap();
    assert_eq!(sheet.frames.len(), 1);
    assert_eq!(sheet.size, (8, 1));
}
