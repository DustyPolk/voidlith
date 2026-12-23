//! Reading a Tiled map as data (SPEC 8.8, `TiledMap::read`): no GPU device is made in this
//! file, so every test here also proves the reader needs none.

use voidlith::prelude::*;
use voidlith::world::tilemap::Prop;
use voidlith::tiled::{Gid, TiledMap};
use std::path::{Path, PathBuf};

const DIR: &str = "tests/assets/tiled";

fn read(path: &str) -> TiledMap {
    TiledMap::read(Path::new(DIR).join(path)).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn a_map_gives_its_tile_ids_with_their_flips() {
    let map = read("map_csv.tmj");
    assert_eq!((map.size, map.tile, map.start), ((6, 4), (4, 4), (0, 0)));
    let ground = map.layer("ground").unwrap();
    assert_eq!(ground.prop("layer"), Some(&Prop::Number(3.0)));

    assert_eq!(ground.cell(0, 1), Gid(1));
    let h = ground.cell(5, 1);
    assert_eq!((h.id(), h.flip_h(), h.flip_v(), h.flip_d()), (3, true, false, false));
    let v = ground.cell(3, 2);
    assert_eq!((v.id(), v.flip_h(), v.flip_v(), v.flip_d()), (1, false, true, false));
    let d = ground.cell(4, 2);
    assert_eq!((d.id(), d.flip_h(), d.flip_v(), d.flip_d()), (3, false, false, true));
    assert_eq!(ground.cell(5, 3), Gid(2));
    assert_eq!(ground.cell(6, 0), Gid(0), "outside the layer is no tile");
    assert_eq!(ground.cell(-1, 0), Gid(0));
}

#[test]
fn a_layer_keeps_its_properties_offset_and_parallax() {
    let map = read("map_csv.tmj");
    let deco = map.layer("deco").unwrap();
    assert_eq!(deco.prop("solid"), Some(&Prop::Bool(true)));
    assert_eq!((deco.look.offset, deco.look.parallax, deco.look.opacity, deco.look.visible), (Vec2::new(2.0, -1.0), Vec2::new(0.5, 0.75), 1.0, true));
    assert!(map.layer("nothing").is_none());
}

#[test]
fn a_tileset_gives_each_tiles_properties_and_image_rectangle() {
    let map = read("map_csv.tmj");
    let set = &map.tilesets[0];
    assert_eq!(set.first_gid, 1);
    assert!(set.image.as_ref().is_some_and(|i| i.ends_with("tiles.png")));
    assert_eq!(set.tiles.len(), 4);
    for (id, x) in [(0, 0), (1, 4), (2, 8), (3, 12)] {
        let r = &set.tile(id).unwrap().image;
        assert_eq!((r.x, r.y, r.w, r.h), (x, 0, 4, 4), "tile {id}");
        assert_eq!(Some(&r.path), set.image.as_ref());
    }
    assert_eq!(set.tile(1).unwrap().prop("solid"), Some(&Prop::Bool(true)));
    assert_eq!(set.tile(2).unwrap().prop("emissive"), Some(&Prop::Number(0.5)));
    assert_eq!(set.tile(0).unwrap().prop("solid"), None);
    let animation: Vec<_> = set.tile(3).unwrap().animation.iter().map(|f| (f.tile, f.ms)).collect();
    assert_eq!(animation, [(3, 100), (0, 100)]);

    let (found, tile) = map.tile(Gid(3 | 0x8000_0000)).expect("the gid's tile, flips left out");
    assert_eq!(found.first_gid, 1);
    assert_eq!(tile.image.x, 8);
    assert!(map.tile(Gid(0)).is_none() && map.tile(Gid(99)).is_none());
}

#[test]
fn an_object_gives_its_class_name_position_size_and_typed_properties() {
    let map = read("map_csv.tmj");
    let hero = map.objects_named("hero").next().unwrap();
    assert_eq!((hero.id, hero.class.as_str(), hero.pos, hero.size, hero.gid), (1, "player", Vec2::new(4.0, 8.0), Vec2::new(4.0, 4.0), Gid(0)));
    assert_eq!(hero.prop("alive"), Some(&Prop::Bool(true)));
    assert_eq!(hero.prop("hp"), Some(&Prop::Number(3.0)));
    assert_eq!(hero.prop("speed"), Some(&Prop::Number(1.5)));
    assert_eq!(hero.prop("title"), Some(&Prop::Text("the \"hero\" & co".into())));
    assert_eq!(hero.prop("notes"), Some(&Prop::Text("line one\nline two".into())));
    assert_eq!(hero.prop("tint"), Some(&Prop::Color([0x11, 0x22, 0x33, 0xff])));
    assert_eq!(hero.prop("sprite"), Some(&Prop::File(Path::new(DIR).join("hero.png"))));

    let lamp = map.objects_named("lamp").next().unwrap();
    assert_eq!((lamp.class.as_str(), lamp.pos, lamp.size), ("light", Vec2::new(18.5, 2.0), Vec2::ZERO));
    assert_eq!(lamp.prop("radius"), Some(&Prop::Number(20.0)));
    assert_eq!(map.object_layers[lamp.layer].name, "things");
}

#[test]
fn an_object_of_a_projects_class_has_the_members_it_left_out() {
    let map = read("project/classes.tmj");
    let resolved = read("project/classes_resolved.tmj");
    assert!(!map.objects.is_empty());
    let sorted = |map: TiledMap| {
        let mut objects = map.objects;
        objects.iter_mut().for_each(|o| o.properties.sort_by(|a, b| a.0.cmp(&b.0)));
        objects
    };
    assert_eq!(sorted(map), sorted(resolved));
}

#[test]
fn groups_templates_and_image_collections_read_with_their_effects_applied() {
    let map = read("groups/groups.tmj");
    let names: Vec<_> = map.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["floor", "moved", "far", "ghost"], "groups are flattened in file order");
    let moved = map.layer("moved").unwrap();
    assert_eq!(moved.look.offset, Vec2::new(9.0, -8.0), "the group's offset is added to the layer's");
    let far = map.layer("far").unwrap();
    assert_eq!((far.look.opacity, far.look.parallax.x), (0.25, 0.25));
    assert!(!map.layer("ghost").unwrap().look.visible, "a layer in a hidden group is hidden");

    let crate_ = map.objects_named("crate").next().unwrap();
    assert_eq!(crate_.prop("hp"), Some(&Prop::Number(5.0)), "the object's own property wins over its template's");
    assert_eq!(crate_.prop("kind"), Some(&Prop::Text("wood".into())), "the template's property stays");
    assert_eq!(crate_.prop("loot"), Some(&Prop::Text("coin".into())));
    assert_eq!(crate_.gid, Gid(1), "the template's tile is the map's gid for that tileset");
    assert_eq!(crate_.pos, Vec2::new(16.0 + 8.0 + 2.0, 16.0 + -8.0 + 1.0 - 8.0), "a tile object's position is moved to its top-left corner");

    let spawn = map.objects_named("spawn").next().unwrap();
    assert_eq!((spawn.class.as_str(), spawn.prop("team")), ("spawn", Some(&Prop::Text("red".into()))));

    let tree = map.objects_named("tree").next().unwrap();
    assert_eq!((tree.gid.id(), tree.gid.flip_h(), tree.gid.flip_v()), (3, true, false));

    let set = &map.tilesets[0];
    assert!(set.image.is_none(), "an image collection has no one image");
    let ids: Vec<bool> = set.tiles.iter().map(Option::is_some).collect();
    assert_eq!(ids, [true, false, true, true], "an id the collection has no tile for is none");
    let (crate_png, tree_png) = (&set.tile(0).unwrap().image, &set.tile(2).unwrap().image);
    assert!(crate_png.path.ends_with("crate.png") && tree_png.path.ends_with("tree.png"));
    assert_eq!((crate_png.w, crate_png.h, tree_png.w, tree_png.h), (8, 8, 8, 16), "each picture has its own size");
    assert_eq!(set.tile(0).unwrap().prop("solid"), Some(&Prop::Bool(true)));
}

/// What a map says, without the names of the files it was read from.
fn content(mut map: TiledMap) -> TiledMap {
    map.path = PathBuf::new();
    map.files.clear();
    for t in &mut map.tilesets {
        t.source = None;
    }
    map
}

#[test]
fn tmj_and_tmx_versions_of_a_map_read_the_same() {
    for (json, xml) in [
        ("map_csv.tmj", "map_csv.tmx"),
        ("map_zlib.tmj", "map_zlib.tmx"),
        ("map_zstd.tmj", "map_zstd.tmx"),
        ("map_csv.tmj", "map_xml.tmx"),
        ("groups/groups.tmj", "groups/groups.tmx"),
        ("infinite/map_csv.tmj", "infinite/map_zstd.tmx"),
        ("project/classes.tmj", "project/classes.tmx"),
        ("images/images.tmj", "images/images.tmx"),
    ] {
        let (a, b) = (read(json), read(xml));
        assert_eq!(content(a), content(b), "{json} and {xml}");
    }
    let groups = read("groups/groups.tmx");
    assert!(groups.files.iter().any(|f| f.ends_with("crate.tx")) && groups.files.iter().any(|f| f.ends_with("props.tsx")) && groups.files.iter().any(|f| f.ends_with("lamp.png")), "{:?}", groups.files);
}

#[test]
fn an_infinite_map_reads_its_chunks_at_negative_coordinates() {
    let map = read("infinite/map_csv.tmj");
    assert!(map.start.0 < 0 || map.start.1 < 0, "{:?}", map.start);
    let layer = &map.layers[0];
    let any = layer.chunks.iter().flat_map(|c| (0..c.size.1 as i32).flat_map(move |y| (0..c.size.0 as i32).map(move |x| (c.at.0 + x, c.at.1 + y)))).find(|&(x, y)| layer.cell(x, y).id() != 0);
    assert!(any.is_some_and(|(x, y)| x >= map.start.0 && y >= map.start.1), "a tile found by its map coordinates");
}

/// A map and a tileset image in a folder of their own, the map's text given.
fn scratch(name: &str, map: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("voidlith_tiled_read_{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(Path::new(DIR).join("tiles.png"), dir.join("tiles.png")).unwrap();
    let path = dir.join("m.tmj");
    std::fs::write(&path, map).unwrap();
    path
}

const SET: &str = r#""tilesets":[{"firstgid":1,"image":"tiles.png","tilewidth":4,"tileheight":4,"columns":4,"tilecount":4,"imagewidth":16,"imageheight":4}]"#;

#[test]
fn a_missing_or_malformed_map_is_an_error_that_names_the_file() {
    let missing = TiledMap::read("tests/assets/tiled/no_such_map.tmj").unwrap_err();
    assert!(missing.starts_with("tests/assets/tiled/no_such_map.tmj"), "{missing}");

    let broken = scratch("json", r#"{"width":2,"layers":["#);
    let e = TiledMap::read(&broken).unwrap_err();
    assert!(e.starts_with(&broken.display().to_string()), "{e}");

    let wrong = scratch("count", &format!(r#"{{"width":2,"height":2,"tilewidth":4,"tileheight":4,{SET},"layers":[{{"type":"tilelayer","name":"ground","data":[1,2,3]}}]}}"#));
    let e = TiledMap::read(&wrong).unwrap_err();
    assert!(e.starts_with(&wrong.display().to_string()) && e.contains("layer 'ground'") && e.contains("expected 4"), "{e}");

    let no_image = scratch("image", r#"{"width":1,"height":1,"tilewidth":4,"tileheight":4,"tilesets":[{"firstgid":1,"image":"gone.png","tilewidth":4,"tileheight":4}],"layers":[]}"#);
    let e = TiledMap::read(&no_image).unwrap_err();
    assert!(e.starts_with(&no_image.display().to_string()) && e.contains("gone.png"), "{e}");

    let iso = scratch("iso", r#"{"orientation":"isometric","width":1,"height":1,"tilewidth":4,"tileheight":4,"tilesets":[],"layers":[]}"#);
    assert!(TiledMap::read(&iso).unwrap_err().contains("orthogonal"));
}

#[test]
fn a_map_with_a_good_layer_reads_from_a_folder_of_its_own() {
    let ok = scratch("ok", &format!(r#"{{"width":2,"height":1,"tilewidth":4,"tileheight":4,{SET},"layers":[{{"type":"tilelayer","name":"ground","data":[1,4]}}]}}"#));
    let map = TiledMap::read(&ok).unwrap();
    assert_eq!(map.layer("ground").unwrap().cell(1, 0), Gid(4));
    assert_eq!(map.pixel_size(), (8, 4));
}

#[test]
fn an_image_layer_reads_its_offset_parallax_repeat_and_tint() {
    let map = read("images/images.tmj");
    let names: Vec<_> = map.image_layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["sky", "hills"]);
    let (sky, hills) = (&map.image_layers[0], &map.image_layers[1]);
    assert!(sky.image.ends_with("images/sky.png") && hills.image.ends_with("images/hills.png"), "{:?} {:?}", sky.image, hills.image);
    assert!(map.files.contains(&hills.image), "the picture is a file the map was read from");
    assert_eq!((sky.repeat, hills.repeat), ((false, false), (true, false)));
    assert_eq!((sky.look.offset, hills.look.offset, hills.look.parallax), (Vec2::ZERO, Vec2::new(0.0, 40.0), Vec2::ONE));
    let c = |v: u32| v as f32 / 255.0;
    assert_eq!(sky.look.tint, [c(0xff), c(0xe0), c(0xc0), 1.0]);
    assert_eq!((sky.slot, hills.slot, map.layer("ground").unwrap().slot, map.object_layers[0].slot), (0, 1, 2, 3));
    assert_eq!(map.layer("ground").unwrap().look.tint, [c(0x80) * c(0xff), c(0xff) * c(0x80), c(0xff) * c(0x80), 1.0]);
    assert_eq!(map.object_layers[0].look.tint, [c(0x80), c(0x80), c(0xff), 1.0]);

    let far = scratch(
        "parallax",
        r##"{"width":1,"height":1,"tilewidth":4,"tileheight":4,"tilesets":[],"layers":[
            {"type":"imagelayer","name":"far","image":"far.png","offsetx":-3,"offsety":5,"parallaxx":0.5,"parallaxy":0.25,"repeatx":true,"repeaty":true,"transparentcolor":"#ff00ff","opacity":0.5},
            {"type":"imagelayer","name":"empty","image":"","visible":true},
            {"type":"imagelayer","name":"after","image":"after.png","visible":false}]}"##,
    );
    let map = TiledMap::read(&far).unwrap();
    let (a, b) = (&map.image_layers[0], &map.image_layers[1]);
    assert_eq!((a.look.offset, a.look.parallax, a.look.opacity, a.repeat), (Vec2::new(-3.0, 5.0), Vec2::new(0.5, 0.25), 0.5, (true, true)));
    assert_eq!(a.transparent, Some([255, 0, 255]));
    assert_eq!((map.image_layers.len(), b.name.as_str(), b.look.visible, b.slot), (2, "after", false, 2), "a layer with no picture is left out but holds its place");
}

#[test]
fn tintcolor_reads_rgb_and_argb() {
    let layers = |a: &str, b: &str| {
        let text = format!(
            r##"{{"width":1,"height":1,"tilewidth":4,"tileheight":4,"tilesets":[],"layers":[
                {{"type":"group","name":"g","tintcolor":"{a}","layers":[{{"type":"imagelayer","name":"in","image":"i.png","tintcolor":"{b}"}}]}},
                {{"type":"imagelayer","name":"plain","image":"i.png"}},
                {{"type":"imagelayer","name":"bad","image":"i.png","tintcolor":"red"}}]}}"##
        );
        TiledMap::read(scratch("tint", &text)).unwrap().image_layers
    };
    let c = |v: u32| v as f32 / 255.0;
    let l = layers("#ff8040", "#80ffffff");
    assert_eq!(l[0].look.tint, [c(0xff), c(0x80), c(0x40), c(0x80)], "#AARRGGBB gives the alpha, and a group's tint passes down");
    assert_eq!(l[1].look.tint, [1.0; 4], "no tint is white");
    assert_eq!(l[2].look.tint, [1.0; 4], "a colour that is not one is left out");
    let l = layers("#80ff0000", "#80ff0000");
    assert_eq!(l[0].look.tint, [c(0xff) * c(0xff), 0.0, 0.0, c(0x80) * c(0x80)], "tints multiply, alpha too");
    let l = layers("00ff00", "#ffffff");
    assert_eq!(l[0].look.tint, [0.0, 1.0, 0.0, 1.0], "the # is optional");
}
