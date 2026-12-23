use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::save::WorldSave;
use std::path::{Path, PathBuf};

const PATTERNS: &str = "tests/assets/tiled/patterns";

fn in_patterns(name: &str) -> PathBuf {
    Path::new(PATTERNS).join(name)
}

#[derive(Clone)]
struct Walker {
    hero: ActorId,
    step: Vec2,
}

impl Game for Walker {
    fn update(&mut self, ctx: &mut Ctx) {
        let Some(hero) = ctx.actors.get_mut(self.hero) else { return };
        hero.pos += self.step;
        let at = hero.pos;
        ctx.world.set_level_focus(at);
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(160.0, 90.0));
    }
}

fn config() -> Config {
    let mut cfg = Config::new("level_stream");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() };
    cfg
}

fn walker_in(world: PathBuf, entry: &str) -> HeadlessGame<Walker> {
    let entry = entry.to_string();
    HeadlessGame::without_gpu(&config(), 1, move |ctx| {
        let hero = ctx.actors.spawn(Actor { survives_level: true, gravity: 0.0, collides: false, ..Actor::at(Vec2::new(5.0, 6.0)) }).unwrap();
        ctx.enter_level(&world, &entry).unwrap();
        Walker { hero, step: Vec2::ZERO }
    })
    .unwrap()
}

fn walker() -> HeadlessGame<Walker> {
    walker_in(in_patterns("stream.world"), "start")
}

fn loaded(h: &HeadlessGame<Walker>) -> Vec<usize> {
    h.engine.world.tilemaps.iter().enumerate().filter(|(_, m)| m.is_loaded()).map(|(i, _)| i).collect()
}

fn teleport(h: &mut HeadlessGame<Walker>, to: Vec2) {
    let hero = h.engine.game.hero;
    h.engine.actors.get_mut(hero).unwrap().pos = to;
}

fn hero_at(h: &HeadlessGame<Walker>) -> Vec2 {
    h.engine.actors.get(h.engine.game.hero).expect("the hero is alive").pos
}

fn map_at(x: f32) -> usize {
    (x / 160.0) as usize * 4
}

fn spawned(h: &HeadlessGame<Walker>) -> Vec<(usize, ActorId)> {
    let level = h.engine.world.level().unwrap();
    level.maps.iter().flat_map(|m| m.spawned.iter().map(move |s| (m.index, s.actor))).collect()
}

#[test]
fn walking_across_four_maps_loads_each_before_it_is_reached() {
    let mut h = walker();
    h.engine.game.step = Vec2::new(2.0, 0.0);
    let mut loaded_at = [None; 4];
    let mut reached_at = [None; 4];
    for tick in 0..400u32 {
        for slot in loaded(&h).into_iter().filter(|s| s % 4 == 0) {
            loaded_at[slot / 4].get_or_insert(tick);
        }
        reached_at[map_at(hero_at(&h).x).min(12) / 4].get_or_insert(tick);
        h.step();
        h.engine.assert_no_errors().unwrap();
    }
    for column in 1..4 {
        let (loaded, reached) = (loaded_at[column].unwrap(), reached_at[column].unwrap());
        assert!(reached >= loaded + 30, "map {column} was loaded at tick {loaded} and reached at tick {reached}");
    }
}

#[test]
fn a_map_left_behind_unloads_and_its_actors_go() {
    let mut h = walker();
    let first = spawned(&h).into_iter().find(|&(map, _)| map == 0).expect("the entry map spawned an actor").1;
    assert!(h.engine.actors.get(first).is_some());
    h.engine.game.step = Vec2::new(2.0, 0.0);
    h.step_ticks(260);
    assert!(hero_at(&h).x > 480.0);
    assert!(!loaded(&h).contains(&0), "map 0 is two maps behind: {:?}", loaded(&h));
    assert!(h.engine.actors.get(first).is_none(), "the actor map 0 spawned went with it");
    assert!(h.engine.actors.get(h.engine.game.hero).is_some());
    assert_eq!(h.engine.world.level_maps().count(), loaded(&h).len());
}

#[test]
fn a_survivor_stays_when_its_map_unloads() {
    let mut h = walker();
    let first = spawned(&h).into_iter().find(|&(map, _)| map == 0).unwrap().1;
    h.engine.actors.get_mut(first).unwrap().survives_level = true;
    h.engine.game.step = Vec2::new(2.0, 0.0);
    h.step_ticks(260);
    assert!(!loaded(&h).contains(&0));
    assert!(h.engine.actors.get(first).is_some(), "an actor marked survives_level stays");
}

#[test]
fn walking_over_a_border_and_back_does_not_reload() {
    let mut h = walker();
    teleport(&mut h, Vec2::new(160.0 - 8.0, 60.0));
    h.step();
    let serials = |h: &HeadlessGame<Walker>| h.engine.world.tilemaps.iter().map(|m| m.serial()).collect::<Vec<_>>();
    let before = serials(&h);
    let waits = h.engine.stats.stream_waits;
    for crossing in 0..20 {
        let x = if crossing % 2 == 0 { 160.0 + 8.0 } else { 160.0 - 8.0 };
        teleport(&mut h, Vec2::new(x, 60.0));
        h.step();
        assert_eq!(serials(&h), before, "crossing {crossing} loaded or unloaded a map");
    }
    assert_eq!(h.engine.stats.stream_waits, waits);
}

#[test]
fn streaming_is_the_same_in_two_runs() {
    let run = || {
        let mut h = walker();
        h.engine.game.step = Vec2::new(2.0, 0.5);
        let mut seen = Vec::new();
        for tick in 0..500 {
            h.step();
            if tick % 20 == 0 {
                seen.push((tick, loaded(&h), h.engine.state_hash()));
            }
        }
        seen
    };
    assert_eq!(run(), run());
}

#[test]
fn a_world_without_the_flag_loads_whole_as_before() {
    let mut h = walker_in(in_patterns("big.world"), "start");
    assert!(h.engine.world.level_stream().is_none());
    assert_eq!(loaded(&h).len(), 16);
    h.engine.game.step = Vec2::new(2.0, 0.0);
    h.step_ticks(300);
    assert_eq!(loaded(&h).len(), 16, "nothing unloads");
    assert_eq!(h.engine.stats.stream_waits, 0);
    h.engine.assert_no_errors().unwrap();
}

#[test]
fn a_world_save_in_a_streamed_world_loads_its_maps() {
    let mut was = walker();
    was.engine.game.step = Vec2::new(2.0, 0.0);
    was.step_ticks(140);
    let maps = loaded(&was);
    assert!(maps.len() > 4 && maps.len() < 16, "maps {maps:?} are loaded");
    let save: WorldSave = was.engine.save_world().unwrap();

    let mut fresh = walker();
    fresh.engine.load_world(&save).unwrap();
    assert_eq!(loaded(&fresh), maps);
    fresh.engine.game.step = was.engine.game.step;
    assert_eq!(fresh.engine.state_hash(), was.engine.state_hash(), "the loaded game is the saved one");
    for tick in 0..120 {
        was.step();
        fresh.step();
        assert_eq!(loaded(&fresh), loaded(&was), "tick {tick}");
        assert_eq!(fresh.engine.state_hash(), was.engine.state_hash(), "tick {tick}");
    }
    let away = spawned(&fresh).iter().find(|&&(map, _)| map == 0).map(|&(_, a)| a);
    if let Some(actor) = away {
        assert!(fresh.engine.actors.get(actor).is_none() || loaded(&fresh).contains(&0));
    }
}

#[test]
fn a_rewind_across_a_streamed_load_is_refused_with_why() {
    let mut h = walker();
    h.engine.game.step = Vec2::new(0.5, 0.0);
    h.step_ticks(10);
    let snap = h.engine.sim.snapshot();
    let hash = h.engine.state_hash();
    h.step_ticks(60);
    assert_eq!(hero_at(&h).x.floor(), 20.0 + 0.5 * 70.0);
    h.engine.sim.restore(&snap).expect("within one map nothing streamed, so the world can be taken back");
    assert_eq!(h.engine.state_hash(), hash);

    h.engine.game.step = Vec2::new(4.0, 0.0);
    h.step_ticks(80);
    let err = h.engine.sim.restore(&snap).unwrap_err();
    assert!(err.starts_with("a neighbouring map was streamed in or out since"), "{err}");
}

#[test]
fn a_door_to_the_far_corner_loads_its_maps_and_unloads_the_old_ones() {
    let mut h = walker();
    let far = h.engine.world.entry_point("far").expect("a door can name a map that is not loaded");
    assert_eq!(far, Vec2::new(3.0 * 160.0 + 80.0, 3.0 * 120.0 + 100.0));
    teleport(&mut h, far);
    h.step();
    assert_eq!(loaded(&h), vec![10, 11, 14, 15]);
    h.engine.assert_no_errors().unwrap();
}

#[test]
fn a_broken_neighbour_is_reported_once_and_stands_as_a_wall() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("level_stream_broken");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for entry in std::fs::read_dir(PATTERNS).unwrap() {
        let from = entry.unwrap().path();
        if from.is_file() {
            std::fs::copy(&from, dir.join(from.file_name().unwrap())).unwrap();
        }
    }
    std::fs::write(dir.join("s_3_0.tmj"), "{ not json").unwrap();
    let mut h = walker_in(dir.join("stream.world"), "start");
    h.engine.game.step = Vec2::new(2.0, 0.0);
    h.step_ticks(100);
    assert!(h.engine.assets.errors().is_empty(), "map 3 is not near yet");
    h.step_ticks(300);
    let errors = h.engine.assets.errors().to_vec();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("s_3_0.tmj"), "{errors:?}");
    assert!(h.engine.world.solid_point(Vec2::new(3.0 * 160.0 + 80.0, 60.0)), "the broken map is solid");
    assert!(loaded(&h).contains(&12) && loaded(&h).contains(&8));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_terrain_layer_in_a_streamed_world_is_refused_and_nothing_is_entered() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("level_stream_terrain");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for entry in std::fs::read_dir(PATTERNS).unwrap() {
        let from = entry.unwrap().path();
        if from.is_file() {
            std::fs::copy(&from, dir.join(from.file_name().unwrap())).unwrap();
        }
    }
    let map = std::fs::read_to_string(dir.join("s_1_1.tmj")).unwrap();
    let terrain = map.replace("\"name\": \"ground\",", "\"name\": \"ground\",\n  \"properties\": [{ \"name\": \"terrain\", \"type\": \"bool\", \"value\": true }],");
    assert_ne!(map, terrain);
    std::fs::write(dir.join("s_1_1.tmj"), terrain).unwrap();
    let mut h = HeadlessGame::without_gpu(&config(), 1, |_| Walker { hero: ActorId::from_number(0.0), step: Vec2::ZERO }).unwrap();
    let err = h.engine.enter_level(dir.join("stream.world"), "start").unwrap_err();
    assert!(err.contains("a streamed world (onlyShowAdjacentMaps) cannot have terrain layers") && err.contains("s_1_1.tmj"), "{err}");
    assert!(h.engine.world.level().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for entry in std::fs::read_dir(PATTERNS).unwrap() {
        let from = entry.unwrap().path();
        if from.is_file() {
            std::fs::copy(&from, dir.join(from.file_name().unwrap())).unwrap();
        }
    }
    dir
}

#[test]
fn a_broken_neighbour_of_the_entry_map_is_a_wall_and_the_level_is_entered() {
    let dir = scratch("level_stream_entry_broken");
    std::fs::write(dir.join("s_1_0.tmj"), "{ not json").unwrap();
    let mut h = walker_in(dir.join("stream.world"), "start");
    h.step_ticks(5);
    assert!(loaded(&h).contains(&4), "the broken map has its wall in its slot");
    assert!(h.engine.world.solid_point(Vec2::new(160.0 + 80.0, 60.0)));
    let errors = h.engine.assets.errors().to_vec();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("s_1_0.tmj"));
}

#[test]
fn a_world_save_with_the_hero_in_a_wall_map_loads() {
    let dir = scratch("level_stream_wall_save");
    std::fs::write(dir.join("s_3_0.tmj"), "{ not json").unwrap();
    let mut was = walker_in(dir.join("stream.world"), "start");
    was.engine.game.step = Vec2::new(2.0, 0.0);
    was.step_ticks(300);
    let save: WorldSave = was.engine.save_world().unwrap();
    let mut fresh = walker_in(dir.join("stream.world"), "start");
    fresh.engine.load_world(&save).unwrap();
    assert_eq!(loaded(&fresh), loaded(&was));
    assert_eq!(fresh.engine.state_hash(), was.engine.state_hash());
}

#[test]
fn a_map_saved_after_it_was_read_ahead_loads_as_it_is() {
    let dir = scratch("level_stream_stale");
    let mut h = walker_in(dir.join("stream.world"), "start");
    h.step();
    assert!(h.engine.stats.stream_reads > 0, "the maps around the entry are being read");
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let file = dir.join("s_2_0.tmj");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("\"class\": \"spawn\"", "\"class\": \"nothing\"")).unwrap();
    h.engine.game.step = Vec2::new(2.0, 0.0);
    while !loaded(&h).contains(&8) {
        h.step();
    }
    let spawned = h.engine.world.level().unwrap().maps.iter().find(|m| m.index == 8).unwrap().spawned.len();
    assert_eq!(spawned, 0, "the map that loaded is the file as it is on disk");
}

#[test]
fn a_map_past_a_gap_loads_before_the_focus_is_in_it() {
    let dir = scratch("level_stream_gap");
    let mut maps = String::new();
    for i in 0..4 {
        maps.push_str(&format!("{{\"fileName\":\"s_{i}_0.tmj\",\"x\":{},\"y\":0,\"width\":160,\"height\":120}},", i * 200));
    }
    maps.pop();
    std::fs::write(dir.join("gap.world"), format!("{{\"onlyShowAdjacentMaps\":true,\"maps\":[{maps}],\"type\":\"world\"}}")).unwrap();
    let mut h = walker_in(dir.join("gap.world"), "start");
    h.engine.game.step = Vec2::new(2.0, 0.0);
    for _ in 0..400 {
        h.step();
        let at = hero_at(&h).x;
        if let Some(i) = (0..4).find(|&i| at >= i as f32 * 200.0 && at < i as f32 * 200.0 + 160.0) {
            assert!(loaded(&h).contains(&i), "the hero at x {at} is in map {i}, which is not loaded");
        }
    }
}

#[test]
fn an_entry_on_the_far_edge_of_the_last_map_loads_it() {
    let dir = scratch("level_stream_edge");
    let text = std::fs::read_to_string(dir.join("s_0_0.tmj")).unwrap();
    assert!(text.contains("\"name\": \"start\""));
    let mut h = walker_in(dir.join("stream.world"), "start");
    let far = h.engine.world.level_stream().unwrap().bounds().unwrap().max;
    teleport(&mut h, far);
    h.step_ticks(3);
    assert!(loaded(&h).contains(&15), "{:?}", loaded(&h));
}
