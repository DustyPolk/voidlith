#![cfg(feature = "tiled")]

use voidlith_sim::assets::{LoadOpts, SheetOrigin, decode_sheet_with, encode_png};
use voidlith_sim::files::{self, Pack};
use voidlith_sim::tiled::{Gid, TiledMap};

#[test]
fn loaders_read_a_mounted_pack_and_the_disk_behind_it() {
    let tile = encode_png(16, 8, &[90u8; 16 * 8 * 4]).unwrap();
    let mut pack = Pack::new();
    pack.insert("packed/art/hero.png", tile.clone());
    pack.insert(
        "packed/art/hero.json",
        br#"{"frames": [
            {"frame": {"x": 0, "y": 0, "w": 8, "h": 8}, "duration": 100},
            {"frame": {"x": 8, "y": 0, "w": 8, "h": 8}, "duration": 100}],
          "meta": {"image": "hero.png", "size": {"w": 16, "h": 8}}}"#
            .to_vec(),
    );
    pack.insert("packed/art/tiles.png", tile);
    pack.insert(
        "packed/maps/room.tmj",
        br#"{"type": "map", "orientation": "orthogonal", "width": 2, "height": 1, "tilewidth": 8, "tileheight": 8, "infinite": false,
          "tilesets": [{"firstgid": 1, "name": "t", "image": "../art/tiles.png", "imagewidth": 16, "imageheight": 8,
                        "tilewidth": 8, "tileheight": 8, "tilecount": 2, "columns": 2}],
          "layers": [{"type": "tilelayer", "name": "ground", "width": 2, "height": 1, "data": [2, 1]}]}"#
            .to_vec(),
    );
    assert!(!std::path::Path::new("packed").exists(), "the packed files must not be on the disk");
    files::mount(pack).unwrap();

    let sheet = decode_sheet_with("packed/art/hero.png".as_ref(), LoadOpts::default()).unwrap();
    assert!(matches!(sheet.origin, SheetOrigin::Sidecar { .. }), "{:?}", sheet.origin);
    assert_eq!(sheet.decoded.frame_count, 2);

    let map = TiledMap::read("packed/maps/room.tmj").unwrap();
    assert_eq!(map.layer("ground").unwrap().cell(0, 0), Gid(2));
    assert!(map.tile(Gid(2)).is_some(), "the tileset's image came from the pack through ../");

    assert!(files::read("Cargo.toml").unwrap().starts_with(b"[package]"), "the disk still serves files the pack lacks");
    assert_eq!(files::read("packed/art/missing.png").unwrap_err().kind(), std::io::ErrorKind::NotFound);
    assert_eq!(files::mount(Pack::new()).unwrap_err(), "an asset pack is already mounted");
}
