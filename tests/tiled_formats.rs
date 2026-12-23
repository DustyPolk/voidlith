//! Every file Tiled saves (SPEC.md section 17.1): `.tmx` maps and `.tsx`
//! tilesets as well as `.tmj` and `.tsj`, in any mix, with layer data in CSV, base64, or
//! base64 compressed with zlib, gzip or zstd; unloading a map; and hot reload of the XML
//! files. The maps in `tests/assets/tiled` were saved by Tiled 1.12 itself from
//! `source.tmx`, by `make.js` there.

use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::assets::Assets;
use voidlith::tiled::load_tiled;
use voidlith::world::tilemap::{FLIP_D, FLIP_H, FLIP_V, Prop, SOLID};
use std::path::{Path, PathBuf};

const DIR: &str = "tests/assets/tiled";

/// Every form of the one map: each layer format, as `.tmx` and as `.tmj`.
const FORMATS: &[&str] = &[
    "map_csv.tmj", "map_base64.tmj", "map_zlib.tmj", "map_gzip.tmj", "map_zstd.tmj", "map_csv.tmx", "map_base64.tmx", "map_zlib.tmx", "map_gzip.tmx",
    "map_zstd.tmx", "map_xml.tmx",
];

fn cfg() -> GfxConfig {
    GfxConfig { virtual_size: (32, 20), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() }
}

fn renderer() -> Headless {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.settings.ambient = Color::WHITE;
    h
}

/// Everything the loader read from a map, in a form two loads can be compared by.
fn summary(h: &Headless, index: usize) -> String {
    let map = &h.world.tilemaps[index];
    let mut out = format!("size {:?} tile {:?} animations {}\n", map.size, map.tile, map.animation_count());
    for (i, l) in map.layers.iter().enumerate() {
        let cells: Vec<u32> = (0..map.size.1 as i32).flat_map(|y| (0..map.size.0 as i32).map(move |x| (x, y))).map(|(x, y)| map.cell(i, x, y)).collect();
        out += &format!("layer {} depth {} parallax {} offset {} cells {cells:?}\n", l.name, l.layer, l.parallax, l.offset);
    }
    for o in &map.objects {
        out += &format!("object {} class {} at {} size {} props {:?}\n", o.name, o.class, o.pos, o.size, o.props);
    }
    out
}

type Image = (u32, u32, Vec<u8>);

fn shot(h: &mut Headless) -> Image {
    h.renderer.begin_frame().camera(Vec2::new(16.0, 10.0));
    h.render();
    h.renderer.read_final()
}

/// A fresh directory under the test build directory.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tiled_formats").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn copy_in(dir: &Path, names: &[&str]) {
    for name in names {
        std::fs::copy(Path::new(DIR).join(name), dir.join(name)).unwrap();
    }
}

/// Makes sure a file just written counts as changed even when the clock did not move.
fn touch(path: &Path, seconds_ahead: u64) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds_ahead);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

#[test]
fn every_format_tiled_saves_reads_as_the_same_map() {
    let mut first: Option<(String, Image)> = None;
    for name in FORMATS {
        let mut h = renderer();
        let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join(name), Vec2::ZERO, 10).unwrap_or_else(|e| panic!("{name}: {e}"));
        let text = summary(&h, index);
        let img = shot(&mut h);
        match &first {
            None => {
                std::fs::create_dir_all("target/shots/73a").unwrap();
                save_png("target/shots/73a/every_format.png", img.0, img.1, &img.2).unwrap();
                let big: Vec<u8> = (0..img.1 * 8).flat_map(|y| (0..img.0 * 8).flat_map(move |x| [x / 8, y / 8])).collect::<Vec<_>>().chunks(2).flat_map(|p| img.2[((p[1] * img.0 + p[0]) * 4) as usize..][..4].to_vec()).collect();
                save_png("target/shots/73a/every_format_x8.png", img.0 * 8, img.1 * 8, &big).unwrap();
                first = Some((text, img));
            }
            Some((want, want_img)) => {
                assert_eq!(&text, want, "{name} reads differently from {}", FORMATS[0]);
                assert!(img == *want_img, "{name} draws differently from {}", FORMATS[0]);
            }
        }
    }

    // And what they all read is the map as made.
    let mut h = renderer();
    let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("map_zstd.tmx"), Vec2::new(100.0, 50.0), 10).unwrap();
    let map = &h.world.tilemaps[index];
    assert_eq!((map.size, map.tile, map.layers.len()), ((6, 4), (4, 4), 2));
    let ground = &map.layers[0];
    assert_eq!((ground.name.as_str(), ground.layer), ("ground", 3), "the layer property `layer` sets the depth");
    let deco = &map.layers[1];
    assert_eq!((deco.name.as_str(), deco.layer, deco.parallax, deco.offset), ("deco", 11, Vec2::new(0.5, 0.75), Vec2::new(2.0, -1.0)));
    let id = |v: u32| v & 0xffff;
    // gid 1 (tile 0 of set.tsx), gid 4 (its animated tile), gid 2 (solid), and flips.
    assert_ne!(id(map.cell(0, 0, 1)), 0);
    assert_eq!(map.cell(0, 1, 1), 0);
    assert_eq!(map.cell(0, 1, 2) & SOLID, SOLID, "tile 1 of set.tsx is solid");
    assert_eq!(map.cell(0, 5, 1) & (FLIP_H | FLIP_V | FLIP_D), FLIP_H);
    assert_eq!(map.cell(0, 3, 2) & (FLIP_H | FLIP_V | FLIP_D), FLIP_V);
    assert_eq!(map.cell(0, 4, 2) & (FLIP_H | FLIP_V | FLIP_D), FLIP_D);
    assert_eq!(id(map.cell(0, 3, 2)), id(map.cell(0, 0, 2)) - 1, "gid 1 and gid 2 are neighbouring tiles");
    assert_eq!(map.cell(1, 0, 0) & SOLID, SOLID, "the layer property `solid`");
    assert_eq!(map.animation_count(), 1, "set.tsx animates its tile 3");

    let hero = &map.objects[0];
    assert_eq!((hero.name.as_str(), hero.class.as_str(), hero.pos, hero.size), ("hero", "player", Vec2::new(104.0, 58.0), Vec2::new(4.0, 4.0)));
    assert_eq!(hero.prop("alive"), Some(&Prop::Bool(true)));
    assert_eq!(hero.number("hp", 0.0), 3.0);
    assert_eq!(hero.number("speed", 0.0), 1.5);
    assert_eq!(hero.text("title"), Some("the \"hero\" & co"));
    assert_eq!(hero.text("notes"), Some("line one\nline two"));
    assert_eq!(hero.file("sprite"), Some(Path::new(DIR).join("hero.png").as_path()), "a file, joined to the map's folder");
    assert_eq!(hero.prop("tint"), Some(&Prop::Color([0x11, 0x22, 0x33, 0xff])));
    assert_eq!(hero.color("tint", Color::BLACK), Color::rgb8(0x11, 0x22, 0x33));
    assert_eq!(hero.id, 1);
    let lamp = &map.objects[1];
    assert_eq!((lamp.class.as_str(), lamp.pos, lamp.size, lamp.number("radius", 0.0)), ("light", Vec2::new(118.5, 52.0), Vec2::ZERO, 20.0));
}

#[test]
fn xml_and_json_files_mix() {
    // A .tmx map whose external tileset is a .tsj, and a .tmj whose is a .tsx (as Tiled
    // saved them all).
    let dir = scratch("mix");
    copy_in(&dir, &["set.tsj", "set.tsx", "tiles.png", "map_gzip.tmx", "map_gzip.tmj"]);
    let tmx = std::fs::read_to_string(dir.join("map_gzip.tmx")).unwrap().replace("set.tsx", "set.tsj");
    std::fs::write(dir.join("map_gzip.tmx"), tmx).unwrap();

    let mut h = renderer();
    let a = load_tiled(&mut h.renderer, &mut h.world, dir.join("map_gzip.tmx"), Vec2::ZERO, 10).unwrap();
    let mut k = renderer();
    let b = load_tiled(&mut k.renderer, &mut k.world, dir.join("map_gzip.tmj"), Vec2::ZERO, 10).unwrap();
    assert_eq!(summary(&h, a), summary(&k, b));
}

#[test]
fn broken_layer_data_is_an_error_not_a_crash() {
    let dir = scratch("broken");
    copy_in(&dir, &["set.tsx", "tiles.png"]);
    let base = std::fs::read_to_string(Path::new(DIR).join("map_zlib.tmj")).unwrap();
    let mut h = renderer();
    let mut try_data = |name: &str, data: &str, compression: &str| {
        let mut map: serde_json::Value = serde_json::from_str(&base).unwrap();
        map["layers"][0]["data"] = data.into();
        map["layers"][0]["compression"] = compression.into();
        let path = dir.join(format!("{name}.tmj"));
        std::fs::write(&path, map.to_string()).unwrap();
        load_tiled(&mut h.renderer, &mut h.world, &path, Vec2::ZERO, 10).unwrap_err()
    };
    let e = try_data("not_zlib", "AAAAAAAAAAAAAAAA", "zlib");
    assert!(e.contains("layer 'ground'") && e.contains("zlib"), "{e}");
    let e = try_data("not_zstd", "AAAAAAAAAAAAAAAA", "zstd");
    assert!(e.contains("zstd"), "{e}");
    let e = try_data("not_base64", "@@@@", "");
    assert!(e.contains("base64"), "{e}");
    let e = try_data("short", "AAAAAA==", "");
    assert!(e.contains("expected 96"), "{e}");
    let e = try_data("unknown", "AAAA", "lz4");
    assert!(e.contains("lz4"), "{e}");
    // A stream that would inflate to 100,000 bytes is read no further than the map needs.
    let e = try_data("bomb", "eNrtwTENAAAAw6DUv+nZ2AEUAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA8GqzZ4aw", "zlib");
    assert!(e.contains("97 bytes of tile data, expected 96"), "{e}");
    assert!(h.world.tilemaps.is_empty(), "nothing is left of a map that failed");

    let e = load_tiled(&mut h.renderer, &mut h.world, {
        let p = dir.join("bad.tmx");
        std::fs::write(&p, "<map width='6' height='4'><layer>").unwrap();
        p
    }, Vec2::ZERO, 10)
    .unwrap_err();
    assert!(e.contains("bad.tmx"), "{e}");
}

#[test]
fn unloading_a_map_frees_its_tiles_and_its_index() {
    let mut h = renderer();
    let count = h.renderer.atlas.count();
    let a = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("map_csv.tmx"), Vec2::ZERO, 10).unwrap();
    let b = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("map_zlib.tmj"), Vec2::new(0.0, 100.0), 10).unwrap();
    assert_eq!(h.renderer.atlas.count(), count + 16, "two maps of two tilesets of four tiles");
    // Cell (0, 2) of the ground is solid; map b lies 100 pixels lower.
    assert!(h.world.solid_point(Vec2::new(1.0, 9.0)));
    assert!(h.world.solid_point(Vec2::new(1.0, 109.0)));
    let before = summary(&h, b);

    assert!(h.renderer.unload_tilemap(&mut h.world, a));
    assert_eq!(h.renderer.atlas.count(), count + 8, "map a's tiles are freed");
    assert!(!h.world.tilemaps[a].is_loaded());
    assert!(h.world.tilemaps[a].layers.is_empty());
    assert!(!h.world.solid_point(Vec2::new(1.0, 9.0)), "an unloaded map does not collide");
    assert_eq!(summary(&h, b), before, "the other map keeps its index and its tiles");
    assert!(!h.renderer.unload_tilemap(&mut h.world, a), "a second time does nothing");
    assert!(!h.renderer.unload_tilemap(&mut h.world, 99));

    // Map a drew nothing; the frame still renders with its empty place.
    let img = shot(&mut h);
    assert!(img.2.chunks(4).all(|p| p[..3] == [0, 0, 0]), "nothing of map a is drawn");

    // The next map takes the free index.
    let c = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("map_gzip.tmx"), Vec2::ZERO, 10).unwrap();
    assert_eq!(c, a);
    assert!(h.world.tilemaps[c].is_loaded());
    assert!(h.world.solid_point(Vec2::new(1.0, 9.0)));
    assert_eq!(h.renderer.atlas.count(), count + 16);

    // Through the asset store, unloading also stops the watch.
    let dir = scratch("unload");
    copy_in(&dir, &["set.tsx", "tiles.png", "map_csv.tmx"]);
    let mut assets = Assets::default();
    let d = assets.load_tiled(&mut h.renderer, &mut h.world, dir.join("map_csv.tmx"), Vec2::ZERO, 10).unwrap();
    assert!(assets.unload_tiled(&mut h.renderer, &mut h.world, d));
    assert_eq!(h.renderer.atlas.count(), count + 16);
    touch(&dir.join("map_csv.tmx"), 5);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0, "an unloaded map is not watched");
    assert!(!h.world.tilemaps[d].is_loaded());

    // A map unloaded behind the store's back is not loaded again into the index either,
    // even when another map has taken it since.
    let e = assets.load_tiled(&mut h.renderer, &mut h.world, dir.join("map_csv.tmx"), Vec2::ZERO, 10).unwrap();
    assert!(h.renderer.unload_tilemap(&mut h.world, e));
    let other = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("map_base64.tmj"), Vec2::new(50.0, 0.0), 10).unwrap();
    assert_eq!(other, e);
    let held = summary(&h, other);
    touch(&dir.join("map_csv.tmx"), 10);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0);
    assert_eq!(summary(&h, other), held, "the store left the other map alone");
}

#[test]
fn xml_maps_and_tilesets_reload_when_saved() {
    let dir = scratch("reload");
    copy_in(&dir, &["set.tsx", "tiles.png", "map_zlib.tmx"]);
    let mut h = renderer();
    let mut assets = Assets::default();
    let index = assets.load_tiled(&mut h.renderer, &mut h.world, dir.join("map_zlib.tmx"), Vec2::ZERO, 10).unwrap();
    let solid = |h: &Headless| h.world.tilemaps[index].cell(0, 1, 2) & SOLID == SOLID;
    assert!(solid(&h));
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0, "nothing changed yet");

    // The .tsx: tile 1 is no longer solid.
    let tsx = std::fs::read_to_string(dir.join("set.tsx")).unwrap();
    std::fs::write(dir.join("set.tsx"), tsx.replace(r#"name="solid" type="bool" value="true""#, r#"name="solid" type="bool" value="false""#)).unwrap();
    touch(&dir.join("set.tsx"), 4);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert!(!solid(&h), "the tileset's edit reached the map");
    assert!(!h.world.solid_point(Vec2::new(5.0, 9.0)));

    // The .tmx: its ground saved again as CSV, with the top-left cell filled.
    let tmx = std::fs::read_to_string(dir.join("map_zlib.tmx")).unwrap();
    let start = tmx.find("<data").unwrap();
    let end = tmx.find("</data>").unwrap() + "</data>".len();
    let csv = "<data encoding=\"csv\">\n6,0,0,0,0,0,\n1,0,4,0,0,2147483651,\n2,2,2,1073741825,536870915,0,\n2,2,2,2,2,2\n</data>";
    std::fs::write(dir.join("map_zlib.tmx"), format!("{}{csv}{}", &tmx[..start], &tmx[end..])).unwrap();
    touch(&dir.join("map_zlib.tmx"), 8);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_ne!(h.world.tilemaps[index].cell(0, 0, 0), 0, "the map's edit is shown");

    // A broken save keeps the map as it was, and says why.
    let held = summary(&h, index);
    std::fs::write(dir.join("map_zlib.tmx"), "<map><layer").unwrap();
    touch(&dir.join("map_zlib.tmx"), 12);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0);
    assert_eq!(summary(&h, index), held);
    let errors = assets.take_errors();
    assert!(errors.iter().any(|e| e.contains("map_zlib.tmx")), "{errors:?}");
}
