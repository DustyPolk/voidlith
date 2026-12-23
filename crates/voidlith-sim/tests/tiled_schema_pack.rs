#![cfg(feature = "tiled")]

use voidlith_sim::assets::encode_png;
use voidlith_sim::files::{self, Pack};
use voidlith_sim::tiled::TiledMap;
use voidlith_sim::world::tilemap::Prop;

const GAME_PROJECT: &str = r#"{
    "propertyTypes": [
        {
            "id": 1,
            "name": "coin_rarity",
            "type": "enum",
            "storageType": "string",
            "values": ["copper", "silver", "gold"],
            "valuesAsFlags": false
        },
        {
            "id": 2,
            "name": "coin",
            "type": "class",
            "useAs": ["object"],
            "members": [
                {"name": "value", "type": "int", "value": 10},
                {"name": "rarity", "type": "string", "propertyType": "coin_rarity", "value": "copper"}
            ]
        }
    ]
}"#;

#[test]
fn mounted_pack_resolves_game_tiled_project_class_defaults_without_disk() {
    let tile = encode_png(16, 8, &[90u8; 16 * 8 * 4]).unwrap();
    let mut pack = Pack::new();
    pack.insert("packed_schema/game.tiled-project", GAME_PROJECT.as_bytes().to_vec());
    pack.insert("packed_schema/art/tiles.png", tile);
    pack.insert(
        "packed_schema/maps/room.tmj",
        br#"{
            "type": "map",
            "orientation": "orthogonal",
            "width": 2,
            "height": 1,
            "tilewidth": 8,
            "tileheight": 8,
            "infinite": false,
            "nextobjectid": 2,
            "tilesets": [{
                "firstgid": 1,
                "name": "t",
                "image": "../art/tiles.png",
                "imagewidth": 16,
                "imageheight": 8,
                "tilewidth": 8,
                "tileheight": 8,
                "tilecount": 2,
                "columns": 2
            }],
            "layers": [{
                "type": "objectgroup",
                "name": "things",
                "objects": [{
                    "id": 1,
                    "name": "stash",
                    "type": "coin",
                    "x": 8,
                    "y": 4,
                    "width": 8,
                    "height": 8
                }]
            }]
        }"#
        .to_vec(),
    );
    assert!(!std::path::Path::new("packed_schema").exists(), "packed files must not exist on disk");
    files::mount(pack).unwrap();

    let map = TiledMap::read("packed_schema/maps/room.tmj").unwrap();
    assert_eq!(map.objects.len(), 1);
    let coin = &map.objects[0];
    assert_eq!(coin.class, "coin");
    assert_eq!(coin.prop("value"), Some(&Prop::Number(10.0)), "game .tiled-project int default filled from mounted Pack");
    assert_eq!(coin.prop("rarity"), Some(&Prop::Text("copper".into())), "game .tiled-project enum default filled from mounted Pack");
}
