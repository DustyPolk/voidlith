//! Pure-CPU tests for `Tilemap` and `TileLayer`: construction, cell edits, undo,
//! animation clock stepping, collision, and object/light queries without a GPU device.

use voidlith::world::tilemap::{CHUNK, FLIP_H, LayerDesc, MapObject, Prop, SOLID, TileAnimation, TileFrame, encode_cell};
use voidlith::prelude::*;
use voidlith::gfx::LightKind;
use voidlith::sim::StateHash;

#[test]
fn tilemap_constructs_edits_and_undoes_cells_without_a_gpu() {
    let tile_a = Sprite(1);
    let tile_b = Sprite(2);
    let mut cells = vec![0u32; 8 * 4];
    cells[4 + 2] = encode_cell(Some(tile_a), 0, true);
    cells[4 + 5] = encode_cell(Some(tile_b), FLIP_H, false);

    let ground = LayerDesc { name: "ground".into(), layer: 10, cells, ..Default::default() };
    let parallax = LayerDesc {
        name: "bg".into(),
        layer: 5,
        cells: vec![encode_cell(Some(tile_a), 0, true); 8 * 4],
        parallax: Vec2::splat(0.5),
        ..Default::default()
    };
    let shifted = LayerDesc {
        name: "bridge".into(),
        layer: 12,
        cells: {
            let mut c = vec![0u32; 8 * 4];
            c[0] = encode_cell(Some(tile_a), 0, true);
            c
        },
        offset: Vec2::new(4.0, 2.0),
        ..Default::default()
    };

    let mut map = Tilemap::new(Vec2::new(16.0, 32.0), (8, 4), (8, 8), vec![ground, parallax, shifted], Vec::new());
    assert!(map.is_loaded());
    assert_eq!(map.start(), (0, 0));
    assert_eq!(map.layers.len(), 3);
    assert_eq!(map.layers[0].chunks(), 1);
    assert_eq!(map.layers[0].chunks_uploaded(), 0);
    assert_eq!(map.layers[0].chunks_drawn(), 0);
    assert_eq!(map.layers[0].reach(), (0, 0));
    assert_eq!(map.last_upload(), 0);

    // Cell reads and grid collision (parallax layers never collide).
    assert_eq!(map.cell(0, 2, 0), 0);
    assert_eq!(map.cell(0, 6, 0), encode_cell(Some(tile_a), 0, true));
    assert_eq!(map.cell(0, 1, 1), encode_cell(Some(tile_b), FLIP_H, false));
    assert_eq!(map.cell(0, -1, 0), 0);
    assert_eq!(map.cell(0, 99, 0), 0);
    assert!(map.solid_at(6, 0));
    assert!(!map.solid_at(1, 1));
    assert!(!map.solid_at(0, 0), "parallax layer does not collide and shifted layer is off-grid");

    // World point & box queries cover both grid cells and offset layers.
    assert!(map.solid(Vec2::new(16.0 + 6.0 * 8.0 + 4.0, 32.0 + 4.0)));
    assert!(!map.solid(Vec2::new(16.0 + 1.0, 32.0 + 1.0)), "before shifted layer offset");
    assert!(map.solid(Vec2::new(16.0 + 4.0 + 1.0, 32.0 + 2.0 + 1.0)), "inside shifted layer cell (0, 0)");
    assert!(map.overlaps(Vec2::new(16.0 + 4.0, 32.0 + 2.0), Vec2::new(16.0 + 6.0, 32.0 + 4.0)));
    assert_eq!(map.solid_extent(), Some((Vec2::new(16.0, 32.0), Vec2::new(16.0 + 64.0 + 4.0, 32.0 + 32.0 + 2.0))));

    // Cell edits, undo log, and state hash determinism.
    map.keep_edits(16);
    let mut hash_before = StateHash::new();
    map.hash_into(&mut hash_before);
    let mark = map.edit_mark();

    let solid_b = encode_cell(Some(tile_b), 0, true);
    map.set_cell(0, 0, 2, solid_b);
    assert_eq!(map.cell(0, 0, 2), solid_b);
    assert_eq!(map.cell(0, 0, 2) & SOLID, SOLID);
    assert!(map.solid_at(0, 2));

    let mut hash_edited = StateHash::new();
    map.hash_into(&mut hash_edited);
    assert_ne!(hash_before.finish(), hash_edited.finish());

    assert!(map.can_undo_edits(mark));
    assert!(map.undo_edits(mark));
    assert_eq!(map.cell(0, 0, 2), 0);
    assert!(!map.solid_at(0, 2));

    let mut hash_restored = StateHash::new();
    map.hash_into(&mut hash_restored);
    assert_eq!(hash_before.finish(), hash_restored.finish());

    // Sparse multi-chunk map works purely on CPU without uploading anything.
    let mut wide = Tilemap::new(Vec2::ZERO, (CHUNK + 16, 8), (8, 8), vec![LayerDesc { name: "wide".into(), layer: 10, ..Default::default() }], Vec::new());
    assert_eq!(wide.layers[0].chunks(), 0);
    assert_eq!(wide.solid_extent(), None);
    wide.set_cell(0, (CHUNK + 2) as i32, 3, encode_cell(Some(tile_a), 0, true));
    assert_eq!(wide.layers[0].chunks(), 1);
    assert!(wide.solid_at((CHUNK + 2) as i32, 3));
    assert!(wide.solid_extent().is_some());
}

/// A rewind undoes the only tile ever set in a chunk: the map is the map it was, and its hash
/// says so, as a rewound session's state hash is compared with the original's.
#[test]
fn undoing_the_only_tile_set_in_a_chunk_hashes_the_map_as_before() {
    let hash = |m: &Tilemap| {
        let mut h = StateHash::new();
        m.hash_into(&mut h);
        h.finish()
    };
    let mut ground = vec![0u32; (CHUNK + 16) as usize * 8];
    ground[3] = encode_cell(Some(Sprite(1)), 0, true);
    let mut map = Tilemap::new(Vec2::ZERO, (CHUNK + 16, 8), (8, 8), vec![LayerDesc { name: "ground".into(), layer: 10, cells: ground, ..Default::default() }], Vec::new());
    map.keep_edits(16);
    let (before, mark) = (hash(&map), map.edit_mark());
    map.set_cell(0, (CHUNK + 2) as i32, 3, encode_cell(Some(Sprite(2)), 0, true));
    assert!(map.undo_edits(mark));
    assert_eq!(map.cell(0, (CHUNK + 2) as i32, 3), 0, "the cell is empty again");
    assert_eq!(hash(&map), before, "the map hashes as it did before the tile was set");
}

#[test]
fn animated_tiles_step_solidity_with_the_clock_without_a_gpu() {
    let spike = Sprite(3);
    let open = Sprite(4);
    let always = Sprite(5);
    let mut cells = vec![0u32; 4 * 2];
    // Animated trap cell (no SOLID bit; solidity comes from animation frames).
    cells[1] = encode_cell(Some(spike), 0, false);
    // Permanently solid cell.
    cells[2] = encode_cell(Some(always), 0, true);

    let shifted = LayerDesc {
        name: "shifted".into(),
        layer: 11,
        cells: {
            let mut c = vec![0u32; 4 * 2];
            c[0] = encode_cell(Some(spike), 0, false);
            c
        },
        offset: Vec2::new(4.0, 0.0),
        ..Default::default()
    };
    let mut map = Tilemap::new(
        Vec2::ZERO,
        (4, 2),
        (8, 8),
        vec![LayerDesc { name: "ground".into(), layer: 10, cells, ..Default::default() }, shifted],
        Vec::new(),
    );

    assert_eq!(map.animation_count(), 0);
    assert!(!map.solid_at(1, 0));
    assert!(map.solid_at(2, 0));

    map.set_animations(&[
        TileAnimation {
            tile: spike,
            frames: vec![TileFrame { sprite: spike, ms: 200, solid: true }, TileFrame { sprite: open, ms: 300, solid: false }],
        },
        // Zero-duration animation is ignored.
        TileAnimation { tile: open, frames: vec![TileFrame { sprite: open, ms: 0, solid: true }] },
    ]);
    assert_eq!(map.animation_count(), 1);

    // Frame 0: [0, 200) ms -> solid on both grid and shifted layers.
    map.set_anim_clock(0);
    assert!(map.solid_at(1, 0));
    assert!(map.solid(Vec2::new(12.0, 4.0)));
    assert!(map.solid(Vec2::new(5.0, 4.0)), "shifted layer anim tile solid at t=0");
    assert!(map.overlaps(Vec2::new(9.0, 1.0), Vec2::new(11.0, 3.0)));

    map.set_anim_clock(199);
    assert!(map.solid_at(1, 0));

    // Frame 1: [200, 500) ms -> not solid, while permanent cell stays solid.
    map.set_anim_clock(200);
    assert!(!map.solid_at(1, 0));
    assert!(!map.solid(Vec2::new(12.0, 4.0)));
    assert!(!map.solid(Vec2::new(5.0, 4.0)), "shifted layer anim tile open at t=200");
    assert!(!map.overlaps(Vec2::new(9.0, 1.0), Vec2::new(11.0, 3.0)));
    assert!(map.solid_at(2, 0));

    // Loops after 500 ms.
    map.set_anim_clock(550);
    assert!(map.solid_at(1, 0));
    map.set_anim_clock(750);
    assert!(!map.solid_at(1, 0));
}

#[test]
fn map_objects_and_lights_are_queried_without_a_gpu() {
    let target = MapObject {
        id: 42,
        name: "exit".into(),
        class: "door".into(),
        pos: Vec2::new(120.0, 40.0),
        size: Vec2::new(16.0, 24.0),
        props: vec![
            ("locked".into(), Prop::Bool(true)),
            ("level".into(), Prop::Number(3.0)),
            ("to".into(), Prop::Text("hall".into())),
            ("tint".into(), Prop::Color([255, 128, 0, 255])),
            ("map".into(), Prop::File("cave.tmj".into())),
        ],
        ..Default::default()
    };
    let trigger = MapObject {
        id: 7,
        name: "switch".into(),
        class: "trigger".into(),
        pos: Vec2::new(16.0, 16.0),
        size: Vec2::new(8.0, 8.0),
        props: vec![("target".into(), Prop::Object(42)), ("meta".into(), Prop::Class(vec![("weight".into(), Prop::Number(2.5))]))],
        ..Default::default()
    };
    let lamp = MapObject {
        id: 10,
        name: "lamp".into(),
        class: "light".into(),
        pos: Vec2::new(32.0, 24.0),
        size: Vec2::ZERO,
        drawn: true,
        props: vec![
            ("radius".into(), Prop::Number(96.0)),
            ("intensity".into(), Prop::Number(1.5)),
            ("shadow".into(), Prop::Text("hard".into())),
            ("color".into(), Prop::Color([255, 200, 100, 255])),
        ],
        ..Default::default()
    };
    let hidden_lamp = MapObject {
        id: 11,
        name: "off".into(),
        class: "light".into(),
        pos: Vec2::new(80.0, 24.0),
        drawn: false,
        ..Default::default()
    };
    let spot = MapObject {
        id: 12,
        name: "beam".into(),
        class: "light".into(),
        pos: Vec2::new(64.0, 10.0),
        drawn: true,
        props: vec![
            ("kind".into(), Prop::Text("spot".into())),
            ("direction".into(), Prop::Number(90.0)),
            ("angle".into(), Prop::Number(60.0)),
            ("shadow".into(), Prop::Text("none".into())),
        ],
        ..Default::default()
    };

    let mut map = Tilemap::new(Vec2::ZERO, (16, 8), (8, 8), Vec::new(), vec![target, trigger, lamp, hidden_lamp, spot]);
    assert_eq!(map.objects_of_class("door").count(), 1);
    assert_eq!(map.objects_of_class("light").count(), 3);
    assert!(map.object(0).is_none());

    let sw = map.object(7).unwrap();
    let door_id = sw.object("target").unwrap();
    assert_eq!(door_id, 42);
    assert_eq!(sw.members("meta").unwrap().len(), 1);

    let door = map.object(door_id).unwrap();
    assert_eq!(door.name, "exit");
    assert!(door.flag("locked", false));
    assert_eq!(door.number("level", 0.0), 3.0);
    assert_eq!(door.text("to"), Some("hall"));
    assert_eq!(door.color("tint", Color::BLACK), Color::rgb8(255, 128, 0));
    assert_eq!(door.file("map").and_then(|p| p.to_str()), Some("cave.tmj"));
    assert_eq!(door.center(), Vec2::new(128.0, 52.0));

    // Only drawn `light` objects are emitted by `each_light`.
    let mut lights = Vec::new();
    map.each_light(|l| lights.push(l));
    assert_eq!(lights.len(), 2);
    assert_eq!(lights[0].pos, Vec2::new(32.0, 24.0));
    assert_eq!(lights[0].radius, 96.0);
    assert_eq!(lights[0].intensity, 1.5);
    assert!(matches!(lights[0].shadow, Shadow::Hard));
    assert!(matches!(lights[1].kind, LightKind::Spot { .. }));
    assert!(matches!(lights[1].shadow, Shadow::None));

    // Toggling `drawn` takes effect immediately on CPU.
    map.objects[2].drawn = false;
    lights.clear();
    map.each_light(|l| lights.push(l));
    assert_eq!(lights.len(), 1);
}
