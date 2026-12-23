//! Pure-CPU tests for Tiled builders (`TilesetBuilder`, `TiledMapBuilder`, `TiledWorldBuilder`,
//! SPEC 8.8). Touches no GPU device and passes under `VOIDLITH_NO_GPU=1`.

use voidlith::prelude::*;
use voidlith::tiled::{
    Frame, Gid, MapEdit, ObjectLayerBuilder, TileLayerBuilder, TileShape, TiledMap, TiledMapBuilder, TiledObjectBuilder, TiledWorld, TiledWorldBuilder, Tileset, TilesetBuilder, WorldMap, edit_map,
    next_object_id,
};
use voidlith::world::tilemap::{FLIP_H, FLIP_V, Prop};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tiled_builders").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a minimal valid RGBA PNG of `w` by `h` filled with `rgba`.
fn write_png(path: &Path, w: u32, h: u32, rgba: [u8; 4]) {
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    let pixels: Vec<u8> = (0..(w * h) as usize).flat_map(|_| rgba).collect();
    writer.write_image_data(&pixels).unwrap();
}

#[test]
fn tileset_builder_sheet_round_trips_through_tileset_read() {
    let dir = scratch("tileset_sheet");
    write_png(&dir.join("tiles.png"), 16, 8, [120, 130, 140, 255]);

    let tsj = dir.join("tiles.tsj");
    TilesetBuilder::from_image("terrain", "tiles.png", 4, 4, 4, 6)
        .material("rock")
        .tile_solid(0, true)
        .tile_material(1, "sand")
        .tile_emissive(2, 0.75)
        .tile_property(2, "tag", Prop::Text("torch".into()))
        .tile_animation(3, [Frame { tile: 3, ms: 120 }, Frame { tile: 4, ms: 180 }])
        .tile_collision_rect(5, 1.0, 2.0, 3.0, 2.0)
        .tile_collision_polygon(4, &[Vec2::new(0.0, 4.0), Vec2::new(4.0, 0.0), Vec2::new(4.0, 4.0)])
        .tile_collision_ellipse(2, 0.0, 0.0, 4.0, 4.0)
        .write(&tsj)
        .unwrap();

    let read = Tileset::read(&tsj).unwrap();
    assert_eq!(read.tiles.len(), 6);
    assert_eq!(read.prop("material"), Some(&Prop::Text("rock".into())));
    assert!(read.image.as_ref().is_some_and(|p| p.ends_with("tiles.png")));
    assert_eq!(read.tile(0).unwrap().prop("solid"), Some(&Prop::Bool(true)));
    assert_eq!(read.tile(1).unwrap().prop("material"), Some(&Prop::Text("sand".into())));
    assert_eq!(read.tile(2).unwrap().prop("emissive"), Some(&Prop::Number(0.75)));
    assert_eq!(read.tile(2).unwrap().prop("tag"), Some(&Prop::Text("torch".into())));
    assert_eq!(read.tile(3).unwrap().animation, vec![Frame { tile: 3, ms: 120 }, Frame { tile: 4, ms: 180 }]);
    let triangle = &read.tile(4).unwrap().collision;
    assert!(matches!(&triangle[..], [TileShape::Polygon { points, .. }] if points == &[Vec2::new(0.0, 4.0), Vec2::new(4.0, 0.0), Vec2::new(4.0, 4.0)]));
    let round = &read.tile(2).unwrap().collision;
    assert!(matches!(&round[..], [TileShape::Polygon { points, min, max }] if points.len() == 16 && *min == Vec2::ZERO && *max == Vec2::splat(4.0)));
    assert_eq!(read.tile(5).unwrap().collision, vec![TileShape::Rect { min: Vec2::new(1.0, 2.0), max: Vec2::new(4.0, 4.0) }]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tileset_builder_collection_round_trips_through_tileset_read() {
    let dir = scratch("tileset_collection");
    write_png(&dir.join("crate.png"), 8, 8, [160, 110, 60, 255]);
    write_png(&dir.join("tree.png"), 8, 16, [40, 140, 50, 255]);

    let tsj = dir.join("props.tsj");
    TilesetBuilder::collection("props")
        .collection_tile(0, "crate.png", 8, 8)
        .collection_tile_rect(2, "tree.png", 0, 4, 8, 12)
        .tile_solid(0, true)
        .tile_emissive(2, 0.25)
        .write(&tsj)
        .unwrap();

    let read = Tileset::read(&tsj).unwrap();
    assert!(read.image.is_none());
    assert_eq!(read.tiles.len(), 3);
    assert!(read.tile(1).is_none());
    assert_eq!((read.tile(0).unwrap().image.w, read.tile(0).unwrap().image.h), (8, 8));
    let tree_rect = &read.tile(2).unwrap().image;
    assert_eq!((tree_rect.x, tree_rect.y, tree_rect.w, tree_rect.h), (0, 4, 8, 12));
    assert_eq!(read.tile(0).unwrap().prop("solid"), Some(&Prop::Bool(true)));
    assert_eq!(read.tile(2).unwrap().prop("emissive"), Some(&Prop::Number(0.25)));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tileset_builder_rejects_invalid_configs_without_touching_disk() {
    let dir = scratch("tileset_invalid");
    let tsj = dir.join("existing.tsj");
    let sentinel = "UNCHANGED_SENTINEL";
    std::fs::write(&tsj, sentinel).unwrap();

    // Missing image on disk fails validation before touching existing file.
    let err = TilesetBuilder::from_image("bad", "missing.png", 8, 8, 2, 2).write(&tsj).unwrap_err();
    assert!(err.contains("missing.png"), "{err}");
    assert_eq!(std::fs::read_to_string(&tsj).unwrap(), sentinel);

    // Zero tile size fails to_json and write.
    let err = TilesetBuilder::from_image("zero", "tiles.png", 0, 8, 2, 2).to_json().unwrap_err();
    assert!(err.contains("tile"), "{err}");

    // Out-of-range tile property id fails.
    let err = TilesetBuilder::from_image("oob", "tiles.png", 8, 8, 2, 2).tile_solid(5, true).to_json().unwrap_err();
    assert!(err.contains("5"), "{err}");

    // Animation referencing nonexistent tile id fails.
    let err = TilesetBuilder::from_image("anim", "tiles.png", 8, 8, 2, 2)
        .tile_animation(0, [Frame { tile: 9, ms: 100 }])
        .to_json()
        .unwrap_err();
    assert!(err.contains("9"), "{err}");

    // Refuses .tsx XML extension.
    write_png(&dir.join("tiles.png"), 16, 8, [255, 255, 255, 255]);
    let tsx = dir.join("bad.tsx");
    let err = TilesetBuilder::from_image("xml", "tiles.png", 8, 8, 2, 2).write(&tsx).unwrap_err();
    assert!(err.contains(".tsj") || err.contains("JSON"), "{err}");
    assert!(!tsx.exists());

    // Image smaller than declared tilecount fails write without touching existing file.
    let err = TilesetBuilder::from_image("too_many", "tiles.png", 8, 8, 4, 8).write(&tsj).unwrap_err();
    assert!(err.contains("tilecount") || err.contains("tiles"), "{err}");
    assert_eq!(std::fs::read_to_string(&tsj).unwrap(), sentinel);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tiled_map_builder_round_trips_external_and_embedded_tilesets_and_tile_layers() {
    let dir = scratch("map_tile_layers");
    write_png(&dir.join("sheet.png"), 16, 8, [80, 120, 160, 255]);
    write_png(&dir.join("decor.png"), 8, 8, [200, 180, 60, 255]);

    TilesetBuilder::from_image("terrain", "sheet.png", 8, 8, 2, 2)
        .tile_solid(0, true)
        .tile_material(1, "sand")
        .write(dir.join("terrain.tsj"))
        .unwrap();

    let embedded = TilesetBuilder::from_image("decor", "decor.png", 8, 8, 1, 1).tile_emissive(0, 0.5);

    let bg = TileLayerBuilder::new("bg", 6, 4)
        .layer(3)
        .parallax(Vec2::new(0.5, 0.75))
        .offset(Vec2::new(2.0, -1.0))
        .opacity(0.5)
        .visible(false)
        .material("bg.wgsl")
        .property("biome", Prop::Text("cavern".into()))
        .fill(Gid(3));

    let ground = TileLayerBuilder::new("ground", 6, 4)
        .solid(true)
        .fill_rect(0, 3, 6, 1, Gid(1))
        .set_cell(2, 2, Gid(2 | FLIP_H))
        .set_cell(3, 2, Gid(1 | FLIP_V));

    let terrain = TileLayerBuilder::new("rock", 6, 4).terrain(true).fill_rect(1, 1, 2, 1, Gid(2));

    let tmj = dir.join("room.tmj");
    TiledMapBuilder::new(6, 4, 8, 8)
        .property("music", Prop::Text("cave.ogg".into()))
        .external_tileset(1, "terrain.tsj")
        .embedded_tileset(3, embedded)
        .tile_layer(bg)
        .tile_layer(ground)
        .tile_layer(terrain)
        .write(&tmj)
        .unwrap();

    let map = TiledMap::read(&tmj).unwrap();
    assert_eq!((map.size, map.tile, map.start), ((6, 4), (8, 8), (0, 0)));
    assert_eq!(map.prop("music"), Some(&Prop::Text("cave.ogg".into())));
    assert_eq!(map.tilesets.len(), 2);
    assert_eq!(map.tilesets[0].first_gid, 1);
    assert!(map.tilesets[0].source.is_some());
    assert_eq!(map.tilesets[1].first_gid, 3);
    assert!(map.tilesets[1].source.is_none());

    let l_bg = map.layer("bg").unwrap();
    assert_eq!(l_bg.prop("layer"), Some(&Prop::Number(3.0)));
    assert_eq!(l_bg.prop("material"), Some(&Prop::File(dir.join("bg.wgsl"))));
    assert_eq!(l_bg.prop("biome"), Some(&Prop::Text("cavern".into())));
    assert_eq!(l_bg.look.parallax, Vec2::new(0.5, 0.75));
    assert_eq!(l_bg.look.offset, Vec2::new(2.0, -1.0));
    assert_eq!(l_bg.look.opacity, 0.5);
    assert!(!l_bg.look.visible);
    assert_eq!(l_bg.cell(0, 0), Gid(3));
    assert_eq!(l_bg.cell(5, 3), Gid(3));

    let l_ground = map.layer("ground").unwrap();
    assert_eq!(l_ground.prop("solid"), Some(&Prop::Bool(true)));
    assert_eq!(l_ground.cell(0, 3), Gid(1));
    assert_eq!(l_ground.cell(5, 3), Gid(1));
    assert_eq!(l_ground.cell(0, 0), Gid(0));
    let fh = l_ground.cell(2, 2);
    assert_eq!((fh.id(), fh.flip_h(), fh.flip_v()), (2, true, false));
    let fv = l_ground.cell(3, 2);
    assert_eq!((fv.id(), fv.flip_h(), fv.flip_v()), (1, false, true));

    let l_terrain = map.layer("rock").unwrap();
    assert_eq!(l_terrain.prop("terrain"), Some(&Prop::Bool(true)));
    assert_eq!(l_terrain.cell(1, 1), Gid(2));
    assert_eq!(l_terrain.cell(2, 1), Gid(2));
    assert_eq!(l_terrain.cell(0, 1), Gid(0));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tiled_map_builder_rejects_invalid_configs_without_touching_disk() {
    let dir = scratch("map_invalid");
    let tmj = dir.join("existing.tmj");
    let sentinel = "MAP_UNCHANGED";
    std::fs::write(&tmj, sentinel).unwrap();

    // Zero dimensions.
    assert!(TiledMapBuilder::new(0, 4, 8, 8).to_json().unwrap_err().contains("zero"));
    assert!(TiledMapBuilder::new(4, 4, 0, 8).to_json().unwrap_err().contains("zero"));

    // Out-of-bounds cell placement.
    let oob_cell = TiledMapBuilder::new(4, 4, 8, 8)
        .tile_layer(TileLayerBuilder::new("g", 4, 4).set_cell(4, 0, Gid(1)))
        .to_json()
        .unwrap_err();
    assert!(oob_cell.contains("out of bounds"), "{oob_cell}");

    // Out-of-bounds rect placement.
    let oob_rect = TiledMapBuilder::new(4, 4, 8, 8)
        .tile_layer(TileLayerBuilder::new("g", 4, 4).fill_rect(2, 2, 3, 2, Gid(1)))
        .to_json()
        .unwrap_err();
    assert!(oob_rect.contains("out of bounds"), "{oob_rect}");

    // Layer dimensions disagree with map dimensions.
    let wrong_dim = TiledMapBuilder::new(4, 4, 8, 8).tile_layer(TileLayerBuilder::new("g", 3, 4)).to_json().unwrap_err();
    assert!(wrong_dim.contains("3x4"), "{wrong_dim}");

    // Wrong cell count passed to set_cells.
    let wrong_cells = TiledMapBuilder::new(2, 2, 8, 8)
        .tile_layer(TileLayerBuilder::new("g", 2, 2).set_cells([Gid(1), Gid(2), Gid(3)]))
        .to_json()
        .unwrap_err();
    assert!(wrong_cells.contains("expected 4"), "{wrong_cells}");

    // Missing external tileset file fails TiledMap::parse before touching disk.
    let missing_ts = TiledMapBuilder::new(4, 4, 8, 8).external_tileset(1, "missing.tsj").write(&tmj).unwrap_err();
    assert!(missing_ts.contains("missing.tsj"), "{missing_ts}");
    assert_eq!(std::fs::read_to_string(&tmj).unwrap(), sentinel);

    // Overlapping embedded tileset GIDs fail.
    let ts_a = TilesetBuilder::from_image("a", "a.png", 8, 8, 2, 4);
    let ts_b = TilesetBuilder::from_image("b", "b.png", 8, 8, 1, 1);
    let overlap = TiledMapBuilder::new(4, 4, 8, 8).embedded_tileset(1, ts_a).embedded_tileset(3, ts_b).to_json().unwrap_err();
    assert!(overlap.contains("overlap"), "{overlap}");

    // Refuses XML .tmx extension.
    let tmx = dir.join("bad.tmx");
    assert!(TiledMapBuilder::new(2, 2, 8, 8).write(&tmx).is_err());
    assert!(!tmx.exists());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tiled_map_builder_round_trips_object_layers_engine_classes_and_edit_map() {
    let dir = scratch("map_objects");
    write_png(&dir.join("tiles.png"), 16, 8, [100, 140, 180, 255]);

    let ts = TilesetBuilder::from_image("tiles", "tiles.png", 8, 8, 2, 2).tile_solid(0, true);

    let objects_layer = ObjectLayerBuilder::new("things")
        .layer(14)
        .ysort(true)
        .draw_order_index()
        .offset(Vec2::new(4.0, -2.0))
        .object(TiledObjectBuilder::entry("start", Vec2::new(16.0, 48.0)))
        .object(
            TiledObjectBuilder::spawn("goblin", Vec2::new(32.0, 40.0), Vec2::new(8.0, 8.0))
                .property("sheet", Prop::Text("goblin".into()))
                .property("behaviour", Prop::Text("patrol".into()))
                .property("tags", Prop::Text("enemy,small".into())),
        )
        .object(
            TiledObjectBuilder::light("spot", Vec2::new(24.0, 12.0))
                .property("kind", Prop::Text("spot".into()))
                .property("shadow", Prop::Text("hard".into()))
                .property("radius", Prop::Number(48.0))
                .property("color", Prop::Color([255, 200, 120, 255])),
        )
        .object(TiledObjectBuilder::sound("drip", Vec2::new(10.0, 10.0), "drip.ogg").property("volume", Prop::Number(0.6)))
        .object(TiledObjectBuilder::solid("lift", Vec2::new(40.0, 24.0), Vec2::new(16.0, 8.0)).property("color", Prop::Color([80, 90, 100, 255])))
        .object(TiledObjectBuilder::solid_tile("crate", Vec2::new(8.0, 32.0), Vec2::new(8.0, 8.0), Gid(1 | FLIP_H)).rotation(90.0))
        .object(TiledObjectBuilder::door("exit", Vec2::new(56.0, 40.0), Vec2::new(8.0, 16.0), "next.tmj", "west"))
        .object(TiledObjectBuilder::bubble("slow", Vec2::new(20.0, 20.0), Vec2::new(16.0, 16.0), 0.25))
        .object(
            TiledObjectBuilder::rect("switch", "trigger", Vec2::new(12.0, 40.0), Vec2::new(8.0, 8.0))
                .id(42)
                .property("target", Prop::Object(1))
                .property("once", Prop::Bool(true)),
        );

    let hidden_layer = ObjectLayerBuilder::new("markers")
        .draw(false)
        .visible(false)
        .object(TiledObjectBuilder::player("hero", Vec2::new(4.0, 40.0), Vec2::new(8.0, 8.0)).visible(false));

    let tmj = dir.join("objects.tmj");
    TiledMapBuilder::new(8, 8, 8, 8)
        .embedded_tileset(1, ts)
        .tile_layer(TileLayerBuilder::new("ground", 8, 8).fill_rect(0, 7, 8, 1, Gid(1)))
        .object_layer(objects_layer)
        .object_layer(hidden_layer)
        .write(&tmj)
        .unwrap();

    let map = TiledMap::read(&tmj).unwrap();
    assert_eq!(map.object_layers.len(), 2);
    assert_eq!(map.object_layers[0].name, "things");
    assert_eq!(map.object_layers[0].prop("layer"), Some(&Prop::Number(14.0)));
    assert_eq!(map.object_layers[0].prop("ysort"), Some(&Prop::Bool(true)));
    assert!(!map.object_layers[0].topdown);
    assert_eq!(map.object_layers[1].prop("draw"), Some(&Prop::Bool(false)));
    assert!(!map.object_layers[1].look.visible);

    let offset = Vec2::new(4.0, -2.0);
    let start = map.objects_named("start").next().unwrap();
    assert_eq!((start.class.as_str(), start.pos, start.size), ("entry", Vec2::new(16.0, 48.0) + offset, Vec2::ZERO));

    let goblin = map.objects_named("goblin").next().unwrap();
    assert_eq!(goblin.prop("sheet"), Some(&Prop::Text("goblin".into())));
    assert_eq!(goblin.prop("behaviour"), Some(&Prop::Text("patrol".into())));
    assert_eq!(goblin.prop("tags"), Some(&Prop::Text("enemy,small".into())));

    let spot = map.objects_named("spot").next().unwrap();
    assert_eq!(spot.prop("kind"), Some(&Prop::Text("spot".into())));
    assert_eq!(spot.prop("shadow"), Some(&Prop::Text("hard".into())));
    assert_eq!(spot.prop("radius"), Some(&Prop::Number(48.0)));
    assert_eq!(spot.prop("color"), Some(&Prop::Color([255, 200, 120, 255])));
    // Unset project class member is filled in by TiledMap::read.
    assert_eq!(spot.prop("intensity"), Some(&Prop::Number(1.0)));

    let drip = map.objects_named("drip").next().unwrap();
    assert_eq!(drip.prop("file"), Some(&Prop::File(dir.join("drip.ogg"))));
    assert_eq!(drip.prop("volume"), Some(&Prop::Number(0.6)));
    assert_eq!(drip.prop("pitch"), Some(&Prop::Number(1.0)));

    let crate_obj = map.objects_named("crate").next().unwrap();
    assert_eq!(crate_obj.class, "solid");
    assert_eq!(crate_obj.pos, Vec2::new(8.0, 32.0) + offset, "tile object top-left round-trips");
    assert_eq!((crate_obj.gid.id(), crate_obj.gid.flip_h(), crate_obj.rotation), (1, true, 90.0));

    let exit = map.objects_named("exit").next().unwrap();
    assert_eq!(exit.prop("map"), Some(&Prop::File(dir.join("next.tmj"))));
    assert_eq!(exit.prop("to"), Some(&Prop::Text("west".into())));

    let slow = map.objects_named("slow").next().unwrap();
    assert_eq!(slow.prop("rate"), Some(&Prop::Number(0.25)));

    let switch = map.objects_named("switch").next().unwrap();
    assert_eq!(switch.id, 42);
    assert_eq!(switch.prop("target"), Some(&Prop::Object(1)));
    assert_eq!(switch.prop("once"), Some(&Prop::Bool(true)));

    let hero = map.objects_named("hero").next().unwrap();
    assert!(!hero.visible);

    // Compatible with Object Editor (`edit_map`) and `next_object_id`.
    let text = std::fs::read_to_string(&tmj).unwrap();
    assert_eq!(next_object_id(&text), Some(43));
    let edited = edit_map(
        &tmj,
        &text,
        &MapEdit::Add {
            class: "light".into(),
            at: Vec2::new(20.0, 20.0),
            name: None,
        },
    )
    .unwrap();
    let reparsed = TiledMap::parse(&tmj, &edited).unwrap();
    assert_eq!(reparsed.objects.len(), map.objects.len() + 1);
    assert_eq!(next_object_id(&edited), Some(44));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tiled_map_builder_rejects_invalid_objects_and_properties() {
    // Explicit object id 0 is invalid.
    let zero_id = TiledMapBuilder::new(4, 4, 8, 8)
        .object_layer(ObjectLayerBuilder::new("o").object(TiledObjectBuilder::entry("a", Vec2::ZERO).id(0)))
        .to_json()
        .unwrap_err();
    assert!(zero_id.contains("id"), "{zero_id}");

    // Duplicate explicit object ids are invalid.
    let dup_id = TiledMapBuilder::new(4, 4, 8, 8)
        .object_layer(
            ObjectLayerBuilder::new("o")
                .object(TiledObjectBuilder::entry("a", Vec2::ZERO).id(7))
                .object(TiledObjectBuilder::entry("b", Vec2::ONE).id(7)),
        )
        .to_json()
        .unwrap_err();
    assert!(dup_id.contains("duplicate") && dup_id.contains("7"), "{dup_id}");

    // Invalid enum value for project class member `light.kind`.
    let bad_enum = TiledMapBuilder::new(4, 4, 8, 8)
        .object_layer(ObjectLayerBuilder::new("o").object(TiledObjectBuilder::light("l", Vec2::ZERO).property("kind", Prop::Text("laser".into()))))
        .to_json()
        .unwrap_err();
    assert!(bad_enum.contains("point") && bad_enum.contains("spot"), "{bad_enum}");

    // Wrong property type for project class member `light.radius`.
    let bad_type = TiledMapBuilder::new(4, 4, 8, 8)
        .object_layer(ObjectLayerBuilder::new("o").object(TiledObjectBuilder::light("l", Vec2::ZERO).property("radius", Prop::Bool(true))))
        .to_json()
        .unwrap_err();
    assert!(bad_type.contains("radius") && bad_type.contains("float"), "{bad_type}");

    // Negative object size is invalid.
    let neg_size = TiledMapBuilder::new(4, 4, 8, 8)
        .object_layer(ObjectLayerBuilder::new("o").object(TiledObjectBuilder::rect("bad", "spawn", Vec2::ZERO, Vec2::new(-4.0, 8.0))))
        .to_json()
        .unwrap_err();
    assert!(neg_size.contains("size"), "{neg_size}");
}

#[test]
fn tiled_world_builder_round_trips_through_tiled_world_read_and_parse() {
    let dir = scratch("world_roundtrip");
    TiledMapBuilder::new(2, 2, 16, 16).write(dir.join("room_a.tmj")).unwrap();
    TiledMapBuilder::new(2, 2, 16, 16).write(dir.join("room_b.tmj")).unwrap();
    let world_path = dir.join("realm.world");
    let builder = TiledWorldBuilder::new()
        .only_show_adjacent_maps(true)
        .map("room_a.tmj", Vec2::new(0.0, 0.0))
        .map_sized("room_b.tmj", Vec2::new(128.0, 32.0), (128, 96));

    let json = builder.to_json().unwrap();
    let parsed = TiledWorld::parse(&world_path, &json).unwrap();
    builder.write(&world_path).unwrap();
    let read = TiledWorld::read(&world_path).unwrap();

    assert_eq!(parsed, read);
    assert_eq!(
        read.maps,
        vec![
            WorldMap {
                path: dir.join("room_a.tmj"),
                pos: Vec2::new(0.0, 0.0),
                size: None
            },
            WorldMap {
                path: dir.join("room_b.tmj"),
                pos: Vec2::new(128.0, 32.0),
                size: Some(Vec2::new(128.0, 96.0))
            },
        ]
    );
    assert!(read.adjacent_only);
    assert!(json.contains("\"onlyShowAdjacentMaps\": true"));
    assert!(json.contains("\"width\": 128"));
    assert!(json.contains("\"height\": 96"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tiled_world_builder_rejects_invalid_configs_without_touching_disk() {
    let dir = scratch("world_invalid");
    let world_path = dir.join("existing.world");
    let sentinel = "WORLD_UNCHANGED";
    std::fs::write(&world_path, sentinel).unwrap();

    // Empty world is refused.
    let empty = TiledWorldBuilder::new().write(&world_path).unwrap_err();
    assert!(empty.contains("no map"), "{empty}");
    assert_eq!(std::fs::read_to_string(&world_path).unwrap(), sentinel);

    // Empty filename is refused.
    let empty_name = TiledWorldBuilder::new().map("", Vec2::ZERO).write(&world_path).unwrap_err();
    assert!(empty_name.contains("fileName") || empty_name.contains("empty"), "{empty_name}");
    assert_eq!(std::fs::read_to_string(&world_path).unwrap(), sentinel);

    // Non-finite position is refused.
    let nan_pos = TiledWorldBuilder::new().map("a.tmj", Vec2::new(f32::NAN, 0.0)).to_json().unwrap_err();
    assert!(nan_pos.contains("finite"), "{nan_pos}");

    // Zero pixel size is refused.
    let zero_sz = TiledWorldBuilder::new().map_sized("a.tmj", Vec2::ZERO, (0, 64)).to_json().unwrap_err();
    assert!(zero_sz.contains("size") || zero_sz.contains("zero"), "{zero_sz}");

    // Missing referenced map file is refused without touching existing file on disk.
    let missing = TiledWorldBuilder::new().map("no_such_room.tmj", Vec2::ZERO).write(&world_path).unwrap_err();
    assert!(missing.contains("map 'no_such_room.tmj' does not exist"), "{missing}");
    assert_eq!(std::fs::read_to_string(&world_path).unwrap(), sentinel);

    let _ = std::fs::remove_dir_all(&dir);
}
