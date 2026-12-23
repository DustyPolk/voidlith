#![cfg(all(feature = "tiled", feature = "save", feature = "rewind", feature = "sim-actors"))]

use glam::{IVec2, UVec2, Vec2};
use voidlith_sim::actors::ActorId;
use voidlith_sim::assets::encode_png;
use voidlith_sim::level::stream::{Rect, STREAM_MARGIN, Stream, StreamId, StreamMap};
use voidlith_sim::level::{LevelMapSave, LevelSave, MapSolid, MapSpawn, MountedMap, Resume, StreamSave, plan, plan_with};
use voidlith_sim::tiled::{ObjectLayerBuilder, TileLayerBuilder, TiledMapBuilder, TiledObjectBuilder, TiledWorldBuilder, TilesetBuilder};
use voidlith_sim::types::Sprite;
use voidlith_sim::view::View;
use voidlith_sim::world::World;
use voidlith_sim::world::tilemap::{LayerDesc, Tilemap, encode_cell};
use voidlith_sim::world::walk::WalkKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("voidlith-level-seam-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_tiny_tileset_png(dir: &Path, name: &str) {
    let pixels = vec![255u8; 8 * 8 * 4];
    let bytes = encode_png(8, 8, &pixels).unwrap();
    std::fs::write(dir.join(name), bytes).unwrap();
}

fn write_simple_map(dir: &Path, name: &str, entries: &[(&str, Vec2)]) -> PathBuf {
    let png = "tiles.png";
    if !dir.join(png).exists() {
        write_tiny_tileset_png(dir, png);
    }
    let ts = TilesetBuilder::from_image("tiles", png, 8, 8, 1, 1);
    let mut map = TiledMapBuilder::new(4, 4, 8, 8)
        .embedded_tileset(1, ts)
        .tile_layer(TileLayerBuilder::new("ground", 4, 4));
    if !entries.is_empty() {
        let mut objs = ObjectLayerBuilder::new("objects");
        for &(entry_name, pos) in entries {
            objs = objs.object(TiledObjectBuilder::point(entry_name, "entry", pos));
        }
        map = map.object_layer(objs);
    }
    let path = dir.join(name);
    map.write(&path).unwrap();
    path
}

fn solid_tilemap(origin: Vec2, size: (u32, u32), tile: (u32, u32), sprite: Sprite) -> Tilemap {
    let mut cells = vec![0u32; (size.0 * size.1) as usize];
    cells[0] = encode_cell(Some(sprite), 0, true);
    let mut map = Tilemap::new(
        origin,
        size,
        tile,
        vec![LayerDesc { name: "walls".into(), layer: 10, cells, ..Default::default() }],
        Vec::new(),
    );
    map.set_tiles(vec![sprite]);
    map
}

fn strip_stream(count: usize, width: f32, height: f32, focus: Vec2) -> Stream {
    let maps = (0..count)
        .map(|i| {
            let min = Vec2::new(i as f32 * width, 0.0);
            StreamMap {
                path: PathBuf::from(format!("strip/m{i}.tmj")),
                origin: min,
                rect: Rect { min, max: min + Vec2::new(width, height) },
            }
        })
        .collect();
    let entries = vec![
        voidlith_sim::level::stream::EntryPoint {
            name: "start".into(),
            feet: Vec2::new(width * 0.5, height * 0.5),
            map: StreamId::new(0),
        },
        voidlith_sim::level::stream::EntryPoint {
            name: "far".into(),
            feet: Vec2::new((count as f32 - 0.5) * width, height * 0.5),
            map: StreamId::new(count - 1),
        },
    ];
    Stream::new(maps, entries, focus, STREAM_MARGIN)
}

#[test]
fn plan_and_check_entry_validate_single_map_and_whole_world() {
    let dir = TempDir::new("plan_whole");
    let map_a = write_simple_map(dir.path(), "a.tmj", &[("west", Vec2::new(8.0, 16.0))]);
    let map_b = write_simple_map(dir.path(), "b.tmj", &[("east", Vec2::new(16.0, 16.0))]);
    let map_dup = write_simple_map(dir.path(), "dup.tmj", &[("west", Vec2::new(4.0, 4.0))]);

    // Single map: valid entry, empty entry, missing entry.
    let ok = plan(&map_a, "west").unwrap();
    assert_eq!(ok.maps.len(), 1);
    assert!(ok.stream.is_none());
    assert!(plan(&map_a, "").is_ok());
    let missing = plan(&map_a, "nowhere").err().unwrap();
    assert!(missing.contains("no entry point named 'nowhere'") && missing.contains("'west'"), "{missing}");

    // Whole multi-map `.world`: valid entry, missing entry.
    let world_path = dir.path().join("whole.world");
    TiledWorldBuilder::new()
        .map("a.tmj", Vec2::ZERO)
        .map("b.tmj", Vec2::new(32.0, 0.0))
        .write(&world_path)
        .unwrap();
    let whole = plan(&world_path, "east").unwrap();
    assert_eq!(whole.maps.len(), 2);
    assert!(whole.stream.is_none());
    assert_eq!(whole.maps[1].origin, Vec2::new(32.0, 0.0));

    // Duplicate entry across two maps in `.world` is rejected naming both maps.
    let dup_world = dir.path().join("dup.world");
    TiledWorldBuilder::new()
        .map("a.tmj", Vec2::ZERO)
        .map("dup.tmj", Vec2::new(32.0, 0.0))
        .write(&dup_world)
        .unwrap();
    let dup_err = plan(&dup_world, "west").err().unwrap();
    assert!(dup_err.contains("more than one entry point is named 'west'"), "{dup_err}");
    assert!(dup_err.contains("a.tmj") && dup_err.contains("dup.tmj"), "{dup_err}");
    let _ = map_b;
    let _ = map_dup;
}

#[test]
fn plan_streamed_checks_entries_handles_broken_neighbours_and_resumes_slots() {
    let dir = TempDir::new("plan_streamed");
    write_simple_map(dir.path(), "m0.tmj", &[("start", Vec2::new(16.0, 16.0))]);
    write_simple_map(dir.path(), "m1.tmj", &[]);
    // m2 is intentionally broken JSON, sized in the `.world` so table reading succeeds.
    std::fs::write(dir.path().join("m2.tmj"), "{ not valid json").unwrap();
    write_simple_map(dir.path(), "m3.tmj", &[("end", Vec2::new(16.0, 16.0))]);

    let world_path = dir.path().join("stream.world");
    TiledWorldBuilder::new()
        .only_show_adjacent_maps(true)
        .map_sized("m0.tmj", Vec2::new(0.0, 0.0), (160, 120))
        .map_sized("m1.tmj", Vec2::new(160.0, 0.0), (160, 120))
        .map_sized("m2.tmj", Vec2::new(320.0, 0.0), (160, 120))
        .map_sized("m3.tmj", Vec2::new(480.0, 0.0), (160, 120))
        .write(&world_path)
        .unwrap();

    // Missing entry error lists existing entries.
    let err = plan(&world_path, "missing").err().unwrap();
    assert!(err.contains("no entry point named 'missing'") && err.contains("'start'") && err.contains("'end'"), "{err}");

    // Entering at `start` loads m0 and m1 (m2 is beyond adjacency & margin).
    let p = plan_with(&world_path, "start", None, STREAM_MARGIN).unwrap();
    assert!(p.stream.is_some());
    assert!(p.broken.is_empty());
    let slots: Vec<Option<usize>> = p.maps.iter().map(|m| m.slot).collect();
    assert_eq!(slots, vec![Some(0), Some(1)]);

    // Entering at `end` (in m3) wants m2 and m3: m2 is a broken neighbour so it lands in `broken`, not Err.
    let p_end = plan_with(&world_path, "end", None, STREAM_MARGIN).unwrap();
    assert_eq!(p_end.maps.iter().map(|m| m.slot).collect::<Vec<_>>(), vec![Some(3)]);
    assert_eq!(p_end.broken.len(), 1);
    assert_eq!(p_end.broken[0].0, 2);

    // Resuming with explicit slots loads m1 and records broken m2 in `broken` even if current is m2.
    let resume = Resume { focus: Vec2::new(340.0, 40.0), current: Some(2), slots: vec![1, 2] };
    let p_resume = plan_with(&world_path, "start", Some(&resume), STREAM_MARGIN).unwrap();
    assert_eq!(p_resume.maps.iter().map(|m| m.slot).collect::<Vec<_>>(), vec![Some(1)]);
    assert_eq!(p_resume.broken.len(), 1);
    assert_eq!(p_resume.broken[0].0, 2);
    assert_eq!(p_resume.stream.as_ref().unwrap().current(), Some(StreamId::new(2)));

    // Duplicate entry in streamed world is rejected.
    write_simple_map(dir.path(), "m1.tmj", &[("start", Vec2::new(8.0, 8.0))]);
    let dup = plan(&world_path, "start").err().unwrap();
    assert!(dup.contains("more than one entry point is named 'start'"), "{dup}");
    assert!(dup.contains("m0.tmj") && dup.contains("m1.tmj"), "{dup}");
}

#[test]
fn streamed_level_entry_mount_unmount_and_spatial_caches_stay_coherent() {
    let mut world = World::in_view(View::Side);
    world.keep_edits(256);
    world.enable_sky_line();
    world.enable_walk_map(&[WalkKind::new(8.0, 8.0)]);

    let stream = strip_stream(4, 160.0, 120.0, Vec2::new(80.0, 60.0));
    let initial_maps = vec![
        MountedMap {
            path: PathBuf::from("strip/m1.tmj"),
            origin: Vec2::new(160.0, 0.0),
            slot: Some(1),
            tilemap: solid_tilemap(Vec2::new(160.0, 0.0), (20, 15), (8, 8), Sprite(2)),
        },
        MountedMap {
            path: PathBuf::from("strip/m0.tmj"),
            origin: Vec2::new(0.0, 0.0),
            slot: Some(0),
            tilemap: solid_tilemap(Vec2::new(0.0, 0.0), (20, 15), (8, 8), Sprite(1)),
        },
    ];

    let epoch0 = world.epoch();
    let mounted = world.begin_level(PathBuf::from("strip/world.world"), "start".into(), Some(stream), None, &[], initial_maps);
    assert_eq!(mounted, vec![1, 0], "returns slot indices in input order");
    assert_ne!(world.epoch(), epoch0, "begin_level advances world epoch");

    // Level::maps is sorted by index, serials match tilemaps, stream slots are reserved.
    assert_eq!(world.tilemaps.len(), 4);
    assert!(world.tilemaps[0].is_loaded());
    assert!(world.tilemaps[1].is_loaded());
    assert!(!world.tilemaps[2].is_loaded());
    assert!(!world.tilemaps[3].is_loaded());
    let level = world.level().unwrap();
    assert_eq!(level.maps.iter().map(|m| m.index).collect::<Vec<_>>(), vec![0, 1]);
    assert_eq!(world.level_maps().count(), 2);
    assert_eq!(world.level_bounds(), Some((Vec2::ZERO, Vec2::new(640.0, 120.0))));
    // Entry point lookup resolves unloaded maps through the Stream ledger.
    assert_eq!(world.entry_point("far"), Some(Vec2::new(560.0, 60.0)));
    // Sky line sees mounted map 0's solid cell at (0, 0).
    assert_eq!(world.sky_y(4.0), 0.0);

    // Attach spawned actor & Moving Solid to map 0 so unmount cleans them up.
    let solid = world.solids.add_box(IVec2::new(16, 16), UVec2::new(8, 8)).unwrap();
    assert!(world.set_level_map_spawns(
        0,
        vec![MapSpawn { object: 11, actor: ActorId::from_parts(2, 1) }],
        vec![MapSolid { object: 12, solid }],
    ));

    // Move focus to map 3: stream_decision asks to load 2, 3 and unload 0, 1.
    world.set_level_focus(Vec2::new(560.0, 60.0));
    let (to_load, to_unload) = {
        let d = world.stream_decision().unwrap();
        (d.load.to_vec(), d.unload.to_vec())
    };
    assert_eq!(to_load, vec![StreamId::new(2), StreamId::new(3)]);
    assert_eq!(to_unload, vec![StreamId::new(0), StreamId::new(1)]);

    let unmounted0 = world.unmount_stream_map(StreamId::new(0));
    assert_eq!(unmounted0.sprites, vec![Sprite(1)]);
    assert_eq!(unmounted0.spawned, vec![MapSpawn { object: 11, actor: ActorId::from_parts(2, 1) }]);
    assert!(world.solids.get(solid).is_none(), "unmount_stream_map removes the map's Moving Solids");
    assert!(!world.tilemaps[0].is_loaded());

    let unmounted1 = world.unmount_stream_map(StreamId::new(1));
    assert_eq!(unmounted1.sprites, vec![Sprite(2)]);
    assert!(!world.tilemaps[1].is_loaded());

    let (idx3, serial3) = world.mount_stream_map(StreamId::new(3), solid_tilemap(Vec2::new(480.0, 0.0), (20, 15), (8, 8), Sprite(4))).unwrap();
    let (idx2, serial2) = world.mount_stream_map(StreamId::new(2), solid_tilemap(Vec2::new(320.0, 0.0), (20, 15), (8, 8), Sprite(3))).unwrap();
    assert_eq!((idx2, idx3), (2, 3));
    assert_eq!(world.tilemaps[2].serial(), serial2);
    assert_eq!(world.tilemaps[3].serial(), serial3);

    let epoch_before_finish = world.epoch();
    world.finish_stream_tick();
    assert_ne!(world.epoch(), epoch_before_finish);
    assert_eq!(world.level().unwrap().maps.iter().map(|m| m.index).collect::<Vec<_>>(), vec![2, 3]);
    assert_eq!(world.level_maps().count(), 2);
    assert!(world.sky_y(4.0).is_infinite(), "sky line rebuilt after unmounting map 0");
    assert_eq!(world.sky_y(324.0), 0.0, "sky line sees newly mounted map 2");
    assert!(world.walk_map().is_some());
}

#[test]
fn broken_map_wall_in_blocks_entry_and_live_stream_slots_with_correct_rewind_barriers() {
    let mut world = World::in_view(View::Side);
    world.keep_edits(256);
    world.enable_sky_line();

    // Initial broken slot 1 is walled in during begin_level (without a separate stream barrier).
    let stream = strip_stream(3, 160.0, 120.0, Vec2::new(80.0, 60.0));
    world.begin_level(
        PathBuf::from("strip/world.world"),
        "start".into(),
        Some(stream),
        None,
        &[StreamId::new(1)],
        vec![MountedMap {
            path: PathBuf::from("strip/m0.tmj"),
            origin: Vec2::ZERO,
            slot: Some(0),
            tilemap: solid_tilemap(Vec2::ZERO, (20, 15), (8, 8), Sprite(1)),
        }],
    );

    assert!(world.tilemaps[1].is_loaded());
    assert!(world.solid_point(Vec2::new(200.0, 50.0)), "broken slot 1 is walled in solid");
    assert!(!world.tilemaps[1].layers[0].visible, "wall-in layer is invisible");
    assert_eq!(world.level().unwrap().maps.iter().map(|m| m.index).collect::<Vec<_>>(), vec![0, 1]);

    // Snapshot inside the entered level can rewind before any live stream event.
    let snap = world.snapshot();
    world.set_level_focus(Vec2::new(100.0, 60.0));
    assert_eq!(world.restore_blocker(&snap), None);
    world.restore_snapshot(&snap, 0).unwrap();
    assert_eq!(world.level_stream().unwrap().focus(), Vec2::new(80.0, 60.0));

    // Live broken slot 2 walled in during streaming DOES erect a stream rewind barrier.
    let walled = world.wall_in_stream_slot(StreamId::new(2));
    assert_eq!(walled, Some(2));
    world.finish_stream_tick();
    assert!(world.solid_point(Vec2::new(400.0, 50.0)));
    assert_eq!(world.sky_y(400.0), 0.0);
    assert_eq!(world.level().unwrap().maps.iter().map(|m| m.index).collect::<Vec<_>>(), vec![0, 1, 2]);
    let why = world.restore_blocker(&snap).expect("live wall-in must block rewind across stream barrier");
    assert!(why.contains("streamed in or out"), "{why}");
    assert!(world.restore_snapshot(&snap, 0).is_err());
}

#[test]
fn manual_tilemap_unload_invalidates_serial_and_remount_replaces_without_duplicates() {
    let mut world = World::in_view(View::Side);
    let stream = strip_stream(2, 160.0, 120.0, Vec2::new(80.0, 60.0));
    world.begin_level(
        PathBuf::from("strip/world.world"),
        "start".into(),
        Some(stream),
        None,
        &[],
        vec![
            MountedMap {
                path: PathBuf::from("strip/m0.tmj"),
                origin: Vec2::ZERO,
                slot: Some(0),
                tilemap: solid_tilemap(Vec2::ZERO, (20, 15), (8, 8), Sprite(1)),
            },
            MountedMap {
                path: PathBuf::from("strip/m1.tmj"),
                origin: Vec2::new(160.0, 0.0),
                slot: Some(1),
                tilemap: solid_tilemap(Vec2::new(160.0, 0.0), (20, 15), (8, 8), Sprite(2)),
            },
        ],
    );

    // Manually unload slot 1: serial is invalidated immediately.
    let freed = world.unload_tilemap(1).unwrap();
    assert_eq!(freed, vec![Sprite(2)]);
    assert_eq!(world.level_maps().count(), 1, "manually unloaded map is no longer a live level map");
    assert!(!world.set_level_map_spawns(1, Vec::new(), Vec::new()), "stale serial rejects spawn recording");
    assert!(world.take_level_map_spawns(1).is_none(), "stale serial rejects spawn clearing");

    // stream_decision sees slot 1 as unloaded and asks to load it again.
    let to_load = world.stream_decision().unwrap().load.to_vec();
    assert_eq!(to_load, vec![StreamId::new(1)]);

    // Remounting slot 1 updates its LevelMap in place with the new serial (no duplicate slot 1).
    let (idx, new_serial) = world.mount_stream_map(StreamId::new(1), solid_tilemap(Vec2::new(160.0, 0.0), (20, 15), (8, 8), Sprite(3))).unwrap();
    assert_eq!(idx, 1);
    assert_eq!(world.level().unwrap().maps.len(), 2, "must not duplicate slot 1 in Level::maps");
    assert_eq!(world.level().unwrap().maps.iter().map(|m| m.index).collect::<Vec<_>>(), vec![0, 1]);
    assert_eq!(world.level_maps().count(), 2);
    assert_eq!(world.tilemaps[1].serial(), new_serial);
}

#[test]
fn rewind_refuses_across_level_entry_and_stream_barriers_without_mutating_world() {
    let mut world = World::in_view(View::Side);
    world.keep_edits(256);

    let before_entry = world.snapshot();
    let stream = strip_stream(2, 160.0, 120.0, Vec2::new(80.0, 60.0));
    world.begin_level(
        PathBuf::from("strip/world.world"),
        "start".into(),
        Some(stream),
        None,
        &[],
        vec![MountedMap {
            path: PathBuf::from("strip/m0.tmj"),
            origin: Vec2::ZERO,
            slot: Some(0),
            tilemap: solid_tilemap(Vec2::ZERO, (20, 15), (8, 8), Sprite(1)),
        }],
    );

    let entry_why = world.restore_blocker(&before_entry).expect("entry barrier blocks rewind");
    assert!(entry_why.contains("level was entered"), "{entry_why}");
    assert!(world.restore_snapshot(&before_entry, 0).is_err());
    assert!(world.level().is_some(), "failed restore must not mutate world");

    let before_stream = world.snapshot();
    world.mount_stream_map(StreamId::new(1), solid_tilemap(Vec2::new(160.0, 0.0), (20, 15), (8, 8), Sprite(2))).unwrap();
    let stream_why = world.restore_blocker(&before_stream).expect("stream mount blocks rewind");
    assert!(stream_why.contains("streamed in or out"), "{stream_why}");
    assert!(world.restore_snapshot(&before_stream, 0).is_err());
    assert!(world.tilemaps[1].is_loaded(), "failed restore must not mutate world");
}

#[test]
fn resume_level_spawns_and_take_level_map_spawns_keep_spawns_and_solids_consistent() {
    let mut world = World::in_view(View::Side);
    let stream = strip_stream(2, 160.0, 120.0, Vec2::new(10.0, 10.0));
    world.begin_level(
        PathBuf::from("strip/world.world"),
        "start".into(),
        Some(stream),
        None,
        &[],
        vec![MountedMap {
            path: PathBuf::from("strip/m0.tmj"),
            origin: Vec2::ZERO,
            slot: Some(0),
            tilemap: solid_tilemap(Vec2::ZERO, (20, 15), (8, 8), Sprite(1)),
        }],
    );

    let solid = world.solids.add_box(IVec2::new(8, 8), UVec2::new(8, 8)).unwrap();
    let save = LevelSave {
        path: "strip/world.world".into(),
        entry: "start".into(),
        stream: Some(StreamSave { focus: [95.0, 45.0], current: Some(0) }),
        maps: vec![
            LevelMapSave {
                slot: 0,
                spawned: vec![(5, [3, 2])],
                solids: vec![(6, [solid.index() as u32, solid.generation()])],
            },
            // Unloaded slot 1 is safely ignored by resume_level_spawns.
            LevelMapSave {
                slot: 1,
                spawned: vec![(9, [7, 1])],
                solids: Vec::new(),
            },
        ],
    };

    world.resume_level_spawns(&save);
    assert_eq!(world.level_stream().unwrap().focus(), Vec2::new(95.0, 45.0));
    assert_eq!(world.level_stream().unwrap().current(), Some(StreamId::new(0)));
    assert_eq!(world.level().unwrap().maps[0].spawned, vec![MapSpawn { object: 5, actor: ActorId::from_parts(3, 2) }]);
    assert_eq!(world.level().unwrap().maps[0].solids, vec![MapSolid { object: 6, solid }]);

    // take_level_map_spawns removes solids from World::solids and returns actors for despawn.
    let cleared = world.take_level_map_spawns(0).expect("slot 0 is a live level map");
    assert_eq!(cleared.spawned, vec![MapSpawn { object: 5, actor: ActorId::from_parts(3, 2) }]);
    assert!(world.solids.get(solid).is_none());
    assert!(world.level().unwrap().maps[0].spawned.is_empty());
    assert!(world.level().unwrap().maps[0].solids.is_empty());
}
