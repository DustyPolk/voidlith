//! Lighting data for tiles and plain images (SPEC.md sections 8.8 and 17.1): side files beside a PNG, `name_n.png`, `name_e.png` and `name_o.png`, give it a
//! per-pixel normal, emissive and occluder map; a Tiled tileset gets the same from side files
//! beside its image, or from the data layers of the Aseprite file its `aseprite` property
//! names. Either reloads when saved. The files in `tests/assets/tiled/lit` are a stone
//! tileset (a domed stud and a bevelled brick), its normal side file and an Aseprite file
//! whose hidden `normal` layer holds the same normals; `make.js` there says how they were made.

use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::assets::Assets;
use voidlith::gfx::BufferView;
use std::path::{Path, PathBuf};

const DIR: &str = "tests/assets/tiled/lit";
const OUT: &str = "target/shots/74b";

type Image = (u32, u32, Vec<u8>);

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (96, 32), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let s = &mut h.renderer.settings;
    s.lighting = true;
    s.ambient = Color::linear(0.02, 0.02, 0.02);
    s.sky_top = Color::BLACK;
    s.sky_bottom = Color::BLACK;
    h
}

/// The map lit by one white light far to its left, or by `lights` when given.
fn shot(h: &mut Headless, lights: &[Light]) -> Image {
    let left = [Light::point(Vec2::new(-40.0, 16.0), 400.0).intensity(0.6).shadow(Shadow::None)];
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 16.0));
        for l in if lights.is_empty() { &left[..] } else { lights } {
            f.light(*l);
        }
    }
    h.render();
    h.renderer.read_final()
}

fn sum(img: &Image, x: u32, y: u32) -> u32 {
    let i = ((y * img.0 + x) * 4) as usize;
    img.2[i..i + 3].iter().map(|&c| c as u32).sum()
}

/// A fresh directory under the test build directory, holding `names` from `DIR`.
fn scratch(name: &str, names: &[&str]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tiled_lighting").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for n in names {
        std::fs::copy(Path::new(DIR).join(n), dir.join(n)).unwrap();
    }
    dir
}

/// Makes sure a file just written counts as changed even when the clock did not move.
fn touch(path: &Path, seconds_ahead: u64) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds_ahead);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

fn save(name: &str, img: &Image) {
    std::fs::create_dir_all(OUT).unwrap();
    save_png(format!("{OUT}/{name}.png"), img.0, img.1, &img.2).unwrap();
}

fn decode(path: &Path) -> Image {
    voidlith::assets::decode_png(path).unwrap()
}

/// On the stud at the map's top-left (x 0 to 15), the side that faces left and the side that
/// faces right.
fn stud_sides(img: &Image) -> (u32, u32) {
    (sum(img, 3, 8), sum(img, 12, 8))
}

#[test]
fn a_normal_side_file_lights_a_tile_per_pixel() {
    let mut h = renderer();
    let index = voidlith::tiled::load_tiled(&mut h.renderer, &mut h.world, format!("{DIR}/lit.tmj"), Vec2::ZERO, 10).unwrap();
    let lit = shot(&mut h, &[]);
    let normals = h.renderer.read_buffer(BufferView::Normal);
    let middle = shot(&mut h, &[Light::point(Vec2::new(48.0, 4.0), 90.0).height(10.0).shadow(Shadow::None)]);
    h.renderer.unload_tilemap(&mut h.world, index);

    // The same tileset image with no side file beside it.
    let flat_dir = scratch("flat", &["stone.png", "stone.tsx", "lit.tmj"]);
    voidlith::tiled::load_tiled(&mut h.renderer, &mut h.world, flat_dir.join("lit.tmj"), Vec2::ZERO, 10).unwrap();
    let flat = shot(&mut h, &[]);
    let flat_middle = shot(&mut h, &[Light::point(Vec2::new(48.0, 4.0), 90.0).height(10.0).shadow(Shadow::None)]);
    save("lit_from_the_left", &lit);
    save("flat_from_the_left", &flat);
    save("lit_from_above", &middle);
    save("flat_from_above", &flat_middle);
    save("normals", &normals);

    // Lit from the left, the stud's left side is bright and its right side dark; without the
    // side file both sides are lit alike.
    let (left, right) = stud_sides(&lit);
    assert!(left > right + 120, "the side facing the light is lit, the other not: {left} against {right}");
    let (fl, fr) = stud_sides(&flat);
    assert!(fl * 10 < fr * 13 && fr <= fl, "without a side file the stud is lit evenly: {fl} against {fr}");
    // Per pixel: across the stud's middle row, brightness falls from left to right.
    let row: Vec<u32> = (1..15).map(|x| sum(&lit, x, 8)).collect();
    assert!(row.windows(2).all(|w| w[0] >= w[1]), "brightness falls across the stud pixel by pixel: {row:?}");
    assert!(row.windows(2).filter(|w| w[0] > w[1]).count() >= 8, "and changes at most pixels: {row:?}");
    // The normal buffer holds the painted normals: the stud's left side points left.
    let i = ((8 * normals.0 + 3) * 4) as usize;
    assert!(normals.2[i] < 100, "the stud's left side points left in the normal buffer: {:?}", &normals.2[i..i + 3]);
}

#[test]
fn an_aseprite_file_lights_a_tileset_as_its_side_file_does() {
    let mut h = renderer();
    let index = voidlith::tiled::load_tiled(&mut h.renderer, &mut h.world, format!("{DIR}/lit.tmj"), Vec2::ZERO, 10).unwrap();
    let from_side_file = shot(&mut h, &[]);
    h.renderer.unload_tilemap(&mut h.world, index);
    // No side file here: the light comes from the Aseprite file's hidden `normal` layer.
    let dir = scratch("aseprite", &["stone.png", "stone.aseprite", "stone_ase.tsx", "lit_ase.tmx", "lit_ase.tmj"]);
    for map in ["lit_ase.tmx", "lit_ase.tmj"] {
        let index = voidlith::tiled::load_tiled(&mut h.renderer, &mut h.world, dir.join(map), Vec2::ZERO, 10).unwrap();
        let from_aseprite = shot(&mut h, &[]);
        save(&format!("aseprite_{}", map.replace('.', "_")), &from_aseprite);
        let differ = from_aseprite.2.as_chunks::<4>().0.iter().zip(from_side_file.2.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
        assert_eq!(differ, 0, "{map}: {differ} pixels differ from the side file's light");
        h.renderer.unload_tilemap(&mut h.world, index);
    }

    // An Aseprite file whose canvas is not the image's size is an error that names both.
    std::fs::write(dir.join("stone_ase.tsx"), std::fs::read_to_string(dir.join("stone_ase.tsx")).unwrap().replace("stone.aseprite", "small.aseprite")).unwrap();
    std::fs::copy("tests/assets/blob.aseprite", dir.join("small.aseprite")).unwrap();
    let e = voidlith::tiled::load_tiled(&mut h.renderer, &mut h.world, dir.join("lit_ase.tmx"), Vec2::ZERO, 10).unwrap_err();
    assert!(e.contains("small.aseprite") && e.contains("stone.png"), "{e}");
}

#[test]
fn saving_the_side_file_changes_the_light_while_the_game_runs() {
    let dir = scratch("reload", &["stone.png", "stone_n.png", "stone.tsx", "lit.tmx"]);
    let mut h = renderer();
    let mut assets = Assets::default();
    assets.load_tiled(&mut h.renderer, &mut h.world, dir.join("lit.tmx"), Vec2::ZERO, 10).unwrap();
    let (left, right) = stud_sides(&shot(&mut h, &[]));
    assert!(left > right + 120);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0, "nothing changed yet");

    // The normals mirrored left to right: now the stud's right side faces the light and its
    // left side faces away.
    let (w, hh, mut px) = decode(&dir.join("stone_n.png"));
    for p in px.as_chunks_mut::<4>().0 {
        p[0] = (256 - p[0] as u32).min(255) as u8;
    }
    save_png(dir.join("stone_n.png").to_str().unwrap(), w, hh, &px).unwrap();
    touch(&dir.join("stone_n.png"), 4);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    let mirrored = shot(&mut h, &[]);
    save("reloaded_mirrored", &mirrored);
    let (left, right) = stud_sides(&mirrored);
    assert!(right > left + 120, "the saved side file turned the light: {left} against {right}");

    // A side file of the wrong size is an error, and the tiles keep their light.
    save_png(dir.join("stone_n.png").to_str().unwrap(), 16, 16, &[128; 16 * 16 * 4]).unwrap();
    touch(&dir.join("stone_n.png"), 8);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0);
    assert_eq!(stud_sides(&shot(&mut h, &[])), (left, right));
    let errors = assets.take_errors();
    assert!(errors.iter().any(|e| e.contains("stone_n.png is 16x16")), "{errors:?}");

    // Taking the side file away leaves the tiles flat.
    std::fs::remove_file(dir.join("stone_n.png")).unwrap();
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    let (fl, fr) = stud_sides(&shot(&mut h, &[]));
    assert!(fl * 10 < fr * 13 && fr <= fl, "without its side file the stud is flat again: {fl} against {fr}");
}

/// Draws `sprite` with its top-left at the screen's top-left and returns the material buffer:
/// red is the emissive strength, green the occluder.
fn material_of(h: &mut Headless, sprite: Sprite) -> Image {
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 16.0));
        f.sprite(sprite, Vec2::ZERO);
    }
    h.render();
    h.renderer.read_buffer(BufferView::Material)
}

fn texel(img: &Image, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

#[test]
fn a_png_takes_glow_and_shadow_from_its_side_files_and_reloads_them() {
    let dir = scratch("png", &[]);
    let file = |n: &str| dir.join(n).to_str().unwrap().to_string();
    // An 8x8 grey lamp; its top half glows, its bottom row blocks light.
    save_png(file("lamp.png"), 8, 8, &[120, 120, 120, 255].repeat(64)).unwrap();
    let glow: Vec<u8> = (0..64).flat_map(|i| if i < 32 { [255, 255, 255, 255] } else { [0, 0, 0, 0] }).collect();
    save_png(file("lamp_e.png"), 8, 8, &glow).unwrap();
    let shadow: Vec<u8> = (0..64).flat_map(|i| if i >= 56 { [0, 0, 0, 255] } else { [0, 0, 0, 0] }).collect();
    save_png(file("lamp_o.png"), 8, 8, &shadow).unwrap();

    let mut h = renderer();
    let mut assets = Assets::default();
    let lamp = assets.load_png(&mut h.renderer, dir.join("lamp.png"), Pivot::TopLeft).unwrap();
    let m = material_of(&mut h, lamp);
    save("png_material", &m);
    assert!(texel(&m, 3, 1)[0] > 200, "the top half glows: {:?}", texel(&m, 3, 1));
    assert_eq!(texel(&m, 3, 5)[0], 0, "the rest does not");
    assert!(texel(&m, 3, 7)[1] > 200, "the bottom row is an occluder: {:?}", texel(&m, 3, 7));
    assert_eq!(texel(&m, 3, 5)[1], 0, "the rest is not");

    // The free loader, unwatched, reads them too.
    let once = voidlith::assets::load_png(&mut h.renderer, dir.join("lamp.png"), Pivot::TopLeft).unwrap();
    assert_eq!(material_of(&mut h, once), m);

    // A normal side file added while the game runs is found: the lamp's left half points left.
    let normal: Vec<u8> = (0..64).flat_map(|i| if i % 8 < 4 { [0, 128, 255, 255] } else { [128, 128, 255, 255] }).collect();
    save_png(file("lamp_n.png"), 8, 8, &normal).unwrap();
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    material_of(&mut h, lamp);
    let n = h.renderer.read_buffer(BufferView::Normal);
    assert!(texel(&n, 1, 4)[0] < 40 && texel(&n, 6, 4)[0] > 100, "the new normals are drawn: {:?} {:?}", texel(&n, 1, 4), texel(&n, 6, 4));

    // Taking the glow away: the lamp no longer glows, and still blocks light.
    std::fs::remove_file(dir.join("lamp_e.png")).unwrap();
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    let m = material_of(&mut h, lamp);
    assert_eq!(texel(&m, 3, 1)[0], 0, "the glow is gone");
    assert!(texel(&m, 3, 7)[1] > 200, "the occluder stays");

    // Without any side file the sprite has no lighting data at all, as before.
    let bare = scratch("bare", &[]);
    std::fs::copy(dir.join("lamp.png"), bare.join("lamp.png")).unwrap();
    let plain = voidlith::assets::load_png(&mut h.renderer, bare.join("lamp.png"), Pivot::TopLeft).unwrap();
    let m = material_of(&mut h, plain);
    assert!(m.2.as_chunks::<4>().0.iter().all(|p| p[0] == 0 && p[1] == 0), "a PNG without side files neither glows nor blocks light");
}
