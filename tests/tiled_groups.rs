//! Group layers, image-collection tilesets and object templates from Tiled (SPEC.md
//! sections 8.8 and 17.1). The maps in `tests/assets/tiled/groups` were
//! saved by Tiled 1.12 itself from `source.tmx`, by `make.js` there, which also checks that
//! Tiled reads the hand-written `.tj` templates.

use voidlith::world::tilemap::{LayerDesc, SOLID, encode_cell};
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::assets::Assets;
use voidlith::tiled::load_tiled;
use std::path::{Path, PathBuf};

const DIR: &str = "tests/assets/tiled/groups";

/// The map as Tiled wrote it: XML with `.tsx` and `.tx`, and JSON with `.tsj` and `.tj`; and
/// the hand-written source.
const FORMATS: &[&str] = &["groups.tmx", "groups.tmj", "source.tmx"];

/// The map is 6 by 4 tiles of 8 pixels; the view shows it whole.
fn renderer() -> Headless {
    let mut h = Headless::new(GfxConfig { virtual_size: (48, 32), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() }, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.settings.ambient = Color::WHITE;
    h
}

type Image = (u32, u32, Vec<u8>);

fn shot(h: &mut Headless) -> Image {
    h.renderer.begin_frame().camera(Vec2::new(24.0, 16.0));
    h.render();
    h.renderer.read_final()
}

fn px(img: &Image, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

/// Saves an image, and a copy 8 times as large, under `target/shots/73a2`.
fn save(name: &str, img: &Image) {
    std::fs::create_dir_all("target/shots/73a2").unwrap();
    save_png(format!("target/shots/73a2/{name}.png"), img.0, img.1, &img.2).unwrap();
    let big: Vec<u8> = (0..img.1 * 8).flat_map(|y| (0..img.0 * 8).flat_map(move |x| img.2[(((y / 8) * img.0 + x / 8) * 4) as usize..][..4].to_vec())).collect();
    save_png(format!("target/shots/73a2/{name}_x8.png"), img.0 * 8, img.1 * 8, &big).unwrap();
}

/// Everything the loader read from a map, in a form two loads can be compared by.
fn summary(h: &Headless, index: usize) -> String {
    let map = &h.world.tilemaps[index];
    let mut out = format!("size {:?} tile {:?}\n", map.size, map.tile);
    for (i, l) in map.layers.iter().enumerate() {
        let cells: Vec<u32> = (0..map.size.1 as i32).flat_map(|y| (0..map.size.0 as i32).map(move |x| (x, y))).map(|(x, y)| map.cell(i, x, y)).collect();
        out += &format!("layer {} depth {} parallax {} offset {} opacity {} visible {} cells {cells:?}\n", l.name, l.layer, l.parallax, l.offset, l.opacity, l.visible);
    }
    for o in &map.objects {
        out += &format!("object {} class {} at {} size {} tile {:?} flip {} {} props {:?}\n", o.name, o.class, o.pos, o.size, o.tile, o.flip_x, o.flip_y, o.props);
    }
    out
}

/// A fresh directory under the test build directory, with the fixture's files in it.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tiled_groups").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for e in std::fs::read_dir(DIR).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), dir.join(e.file_name())).unwrap();
    }
    dir
}

/// Makes sure a file just written counts as changed even when the clock did not move.
fn touch(path: &Path, seconds_ahead: u64) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds_ahead);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

fn edit(path: &Path, from: &str, to: &str, seconds_ahead: u64) {
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{} has no {from:?}", path.display());
    std::fs::write(path, text.replace(from, to)).unwrap();
    touch(path, seconds_ahead);
}

#[test]
fn every_form_reads_as_the_same_map() {
    let mut first: Option<(String, Image)> = None;
    for name in FORMATS {
        let mut h = renderer();
        let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join(name), Vec2::ZERO, 10).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (text, img) = (summary(&h, index), shot(&mut h));
        match &first {
            None => {
                save("groups", &img);
                first = Some((text, img));
            }
            Some((want, want_img)) => {
                assert_eq!(&text, want, "{name} reads differently from {}", FORMATS[0]);
                assert!(img == *want_img, "{name} draws differently from {}", FORMATS[0]);
            }
        }
    }
}

#[test]
fn a_group_passes_its_offset_parallax_opacity_and_visibility_to_its_layers() {
    let mut h = renderer();
    let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("groups.tmx"), Vec2::ZERO, 10).unwrap();
    let map = &h.world.tilemaps[index];
    let names: Vec<&str> = map.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["floor", "moved", "far", "ghost"], "the layers of groups, in file order; groups themselves are not layers");
    // The object layer "things", between "moved" and "far", takes layer 12 (SPEC 8.8).
    assert_eq!(map.layers.iter().map(|l| l.layer).collect::<Vec<_>>(), [10, 11, 13, 14]);
    assert!(map.objects.iter().all(|o| o.layer == 12));
    let floor = &map.layers[0];
    assert_eq!((floor.offset, floor.parallax, floor.opacity, floor.visible), (Vec2::ZERO, Vec2::ONE, 1.0, true));
    // "shifted" is offset (8, -8); "moved" in it (1, 0) more.
    assert_eq!(map.layers[1].offset, Vec2::new(9.0, -8.0));
    // "back" has parallax x 0.5 and opacity 0.5; "far" in it the same again, and offset y 2.
    let far = &map.layers[2];
    assert_eq!((far.offset, far.parallax, far.opacity, far.visible), (Vec2::new(0.0, 2.0), Vec2::new(0.25, 1.0), 0.25, true));
    // "ghost" is in the hidden group "hidden", in "back".
    let ghost = &map.layers[3];
    assert_eq!((ghost.visible, ghost.parallax, ghost.opacity), (false, Vec2::new(0.5, 1.0), 0.5));

    // In the picture: the floor's crates, and "moved"'s crate 9 right of and 8 above its
    // cell (0, 1), not in it.
    let img = shot(&mut h);
    let (body, rim) = ([192, 96, 32], [96, 32, 0]);
    assert_eq!((px(&img, 3, 27), px(&img, 3, 24)), (body, rim), "a floor crate");
    assert_eq!((px(&img, 9, 3), px(&img, 16, 3), px(&img, 12, 0)), (body, body, rim), "the moved crate");
    assert_eq!((px(&img, 8, 3), px(&img, 17, 3), px(&img, 3, 11)), ([0; 3], [0; 3], [0; 3]), "nothing where it would be without its groups' offset");
    // The hidden group's crate is not drawn: shown, it adds crate pixels.
    let crates = |img: &Image| img.2.chunks(4).filter(|p| p[..3] == body).count();
    h.world.tilemaps[index].layers[3].visible = true;
    let shown = shot(&mut h);
    h.world.tilemaps[index].layers[3].visible = false;
    assert!(crates(&shown) > crates(&img), "a layer in a hidden group draws nothing");
    // The far lamp, a quarter shown: 4 of its 16 pixels.
    let lit = (0..48).flat_map(|x| (0..16).map(move |y| (x, y))).filter(|&(x, y)| px(&img, x, y)[0] > 200 && px(&img, x, y)[2] > 100).count();
    assert_eq!(lit, 4, "a quarter of a 4x4 lamp, dithered");
}

#[test]
fn an_image_collection_draws_each_image_at_its_own_size() {
    let mut h = renderer();
    let count = h.renderer.atlas.count();
    let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("groups.tmj"), Vec2::ZERO, 10).unwrap();
    assert_eq!(h.renderer.atlas.count(), count + 3, "a sprite for each of the three images, none for the id with no tile");
    let map = &h.world.tilemaps[index];
    // props.tsx: id 0 crate (8x8, solid), id 1 none, id 2 tree (8x16), id 3 lamp (4x4).
    let id = |x, y| map.cell(0, x, y) & 0xffff;
    assert_eq!(map.cell(0, 0, 3) & SOLID, SOLID, "the crate's property `solid`");
    assert_eq!(map.cell(0, 1, 2) & SOLID, 0);
    assert_eq!(id(5, 2), Sprite::MISSING.0 as u32 + 1, "gid 2, the id with no tile, is the placeholder");
    let sizes: Vec<(u32, u32)> = [(0, 3), (1, 2), (3, 2)].iter().map(|&(x, y)| h.renderer.atlas.size(Sprite(id(x, y) as u16 - 1))).collect();
    assert_eq!(sizes, [(8, 8), (8, 16), (4, 4)]);

    // Each picture sits on its cell's bottom-left corner: the tree, taller than the cell,
    // is drawn whole, its top 8 rows over the cell above; the lamp fills the
    // bottom-left quarter of its cell, and glows.
    let img = shot(&mut h);
    let (leaves, trunk) = ([32, 160, 64], [128, 64, 32]);
    assert_eq!((px(&img, 8, 16), px(&img, 15, 17), px(&img, 11, 18), px(&img, 12, 23)), (leaves, leaves, trunk, trunk));
    assert_eq!((px(&img, 8, 8), px(&img, 15, 15)), (leaves, leaves), "the tree's top, over the cell above its own");
    assert_eq!((px(&img, 8, 20), px(&img, 15, 23)), ([0; 3], [0; 3]), "the tree is clear beside its trunk");
    assert!((24..28).all(|x| (20..24).all(|y| px(&img, x, y)[0] == 255)), "the lamp, in the cell's bottom-left corner");
    assert!((28..32).all(|x| (16..24).all(|y| px(&img, x, y) == [0; 3])), "and clear beside it");
    assert!((24..28).all(|x| (16..20).all(|y| px(&img, x, y) == [0; 3])), "and above it");
}

#[test]
fn a_templated_object_reads_its_template_and_its_own_values() {
    for name in FORMATS {
        let mut h = renderer();
        let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join(name), Vec2::new(100.0, 50.0), 10).unwrap();
        let map = &h.world.tilemaps[index];
        let crate_sprite = Sprite((map.cell(0, 0, 3) & 0xffff) as u16 - 1);
        let tree_sprite = Sprite((map.cell(0, 1, 2) & 0xffff) as u16 - 1);
        let [crate_, spawn, tree] = &map.objects[..] else { panic!("{name}: {:?}", map.objects) };

        // crate.tx: a tile object, name and class "crate", hp 3, kind "wood". The object sets
        // hp 5 and adds loot; it lies at (16, 16), its bottom-left corner, in "things"
        // (offset (2, 1)) in "shifted" (offset (8, -8)).
        assert_eq!((crate_.name.as_str(), crate_.class.as_str()), ("crate", "crate"), "{name}");
        assert_eq!(crate_.number("hp", 0.0), 5.0, "{name}: the object's own value wins");
        assert_eq!(crate_.text("kind"), Some("wood"), "{name}: the template's value");
        assert_eq!(crate_.text("loot"), Some("coin"), "{name}: the object's own property");
        assert_eq!(crate_.props.len(), 3, "{name}: {:?}", crate_.props);
        assert_eq!((crate_.pos, crate_.size), (Vec2::new(126.0, 51.0), Vec2::new(8.0, 8.0)), "{name}: the top-left corner, in the world");
        assert_eq!((crate_.tile, crate_.flip_x, crate_.flip_y), (Some(crate_sprite), false, false), "{name}: the template's tile, as the map's sprite");

        // spawn.tx: a rectangle, no tile.
        assert_eq!((spawn.name.as_str(), spawn.class.as_str(), spawn.text("team")), ("spawn", "spawn", Some("red")), "{name}");
        assert_eq!((spawn.pos, spawn.size, spawn.tile), (Vec2::new(150.0, 51.0), Vec2::new(8.0, 4.0), None), "{name}");

        // A plain tile object, mirrored: gid 3 with Tiled's horizontal flip bit.
        assert_eq!((tree.class.as_str(), tree.tile, tree.flip_x, tree.flip_y), ("prop", Some(tree_sprite), true, false), "{name}");
        assert_eq!(tree.pos, Vec2::new(134.0, 59.0), "{name}");
    }
}

#[test]
fn templates_and_images_reload_when_saved() {
    let dir = scratch("reload");
    let mut h = renderer();
    let mut assets = Assets::default();
    let count = h.renderer.atlas.count();
    let index = assets.load_tiled(&mut h.renderer, &mut h.world, dir.join("groups.tmx"), Vec2::ZERO, 10).unwrap();
    let kind = |h: &Headless| h.world.tilemaps[index].objects[0].text("kind").map(str::to_string);
    assert_eq!(kind(&h).as_deref(), Some("wood"));

    // A template saved again reaches the objects made from it.
    edit(&dir.join("crate.tx"), r#"value="wood""#, r#"value="iron""#, 4);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(kind(&h).as_deref(), Some("iron"));

    // An image of the collection saved again: the tile keeps its sprite, with the new size.
    let lamp = Sprite((h.world.tilemaps[index].cell(0, 3, 2) & 0xffff) as u16 - 1);
    std::fs::copy(dir.join("crate.png"), dir.join("lamp.png")).unwrap();
    touch(&dir.join("lamp.png"), 8);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(h.world.tilemaps[index].cell(0, 3, 2) & 0xffff, lamp.0 as u32 + 1);
    assert_eq!(h.renderer.atlas.size(lamp), (8, 8));

    // A tile taken out of the collection frees its sprite, and its cells show the placeholder.
    edit(&dir.join("props.tsx"), r#"<image source="lamp.png" width="4" height="4"/>"#, "", 12);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(h.renderer.atlas.count(), count + 2);
    assert_eq!(h.world.tilemaps[index].cell(0, 3, 2) & 0xffff, Sprite::MISSING.0 as u32 + 1);

    // Visibility: a layer the game hid stays hidden through a reload, and one the file shows
    // again is shown.
    h.world.tilemaps[index].layers[0].visible = false;
    edit(&dir.join("groups.tmx"), r#"name="hidden" visible="0""#, r#"name="hidden""#, 16);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    let visible: Vec<bool> = h.world.tilemaps[index].layers.iter().map(|l| l.visible).collect();
    assert_eq!(visible, [false, true, true, true]);
    assert_eq!(h.renderer.atlas.count(), count + 2);
    assert!(assets.unload_tiled(&mut h.renderer, &mut h.world, index));
    assert_eq!(h.renderer.atlas.count(), count, "unloading frees the collection's sprites");
}

#[test]
fn a_template_whose_tileset_the_map_lacks_is_an_error() {
    let dir = scratch("lacks");
    edit(&dir.join("groups.tmx"), r#"source="props.tsx""#, r#"source="props.tsj""#, 0);
    edit(&dir.join("crate.tx"), r#"source="props.tsx""#, r#"source="other.tsx""#, 0);
    std::fs::copy(dir.join("props.tsx"), dir.join("other.tsx")).unwrap();
    let mut h = renderer();
    let e = load_tiled(&mut h.renderer, &mut h.world, dir.join("groups.tmx"), Vec2::ZERO, 10).unwrap_err();
    assert!(e.contains("crate.tx") && e.contains("other.tsx") && e.contains("not one of the map's"), "{e}");
    assert!(h.world.tilemaps.is_empty());
    // A template that is not there.
    std::fs::remove_file(dir.join("crate.tx")).unwrap();
    let e = load_tiled(&mut h.renderer, &mut h.world, dir.join("groups.tmx"), Vec2::ZERO, 10).unwrap_err();
    assert!(e.contains("crate.tx"), "{e}");
}

#[test]
fn layer_opacity_dithers_and_a_hidden_layer_still_collides() {
    let mut h = renderer();
    let s = h.renderer.add_sprite(8, 8, &[255; 8 * 8 * 4], None, (0, 0)).unwrap();
    let full = vec![encode_cell(Some(s), 0, true); 6 * 4];
    let layer = |name: &str, opacity: f32, visible: bool| LayerDesc { name: name.into(), layer: 5, cells: full.clone(), opacity, visible, ..Default::default() };

    let drawn = |desc: LayerDesc| {
        let mut h = renderer();
        let s2 = h.renderer.add_sprite(8, 8, &[255; 8 * 8 * 4], None, (0, 0)).unwrap();
        assert_eq!(s2, s);
        let map = h.world.add_tilemap(Vec2::ZERO, (6, 4), (8, 8), vec![desc], Vec::new());
        let img = shot(&mut h);
        let n = img.2.chunks(4).filter(|p| p[0] > 0).count();
        (n, h.world.solid_point(Vec2::new(4.0, 4.0)), map)
    };
    assert_eq!(drawn(layer("full", 1.0, true)).0, 48 * 32);
    let (half, solid, _) = drawn(layer("half", 0.5, true));
    assert_eq!(half, 48 * 32 / 2, "opacity 0.5 shows 8 of every 16 pixels");
    assert!(solid);
    assert_eq!(drawn(layer("quarter", 0.25, true)).0, 48 * 32 / 4);
    assert_eq!(drawn(layer("none", 0.0, true)).0, 0);
    let (n, solid, _) = drawn(layer("hidden", 1.0, false));
    assert_eq!(n, 0, "a hidden layer draws nothing");
    assert!(solid, "and still collides");
    save("opacity_half", &{
        let mut h = renderer();
        h.renderer.add_sprite(8, 8, &[255; 8 * 8 * 4], None, (0, 0)).unwrap();
        h.world.add_tilemap(Vec2::ZERO, (6, 4), (8, 8), vec![layer("half", 0.5, true)], Vec::new());
        shot(&mut h)
    });
}
