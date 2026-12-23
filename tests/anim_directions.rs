//! Animations as Aseprite plays them (SPEC 17.1): a tag's direction and
//! repeat count, and frame events from the user data of cels and tags.
//!
//! `tests/assets/directions.aseprite` was saved by Aseprite 1.3.18. It has six frames of
//! 100 ms. Frame 1 has the event `step` and frame 2 the event `hit` (user data on their
//! cels). Its tags: `forward`, `reverse`, `pingpong` and `pingpong_reverse` over frames 0
//! to 3, playing forever; `twice_back`, ping-pong over 0 to 3, repeating 2; and `once`,
//! forward over 4 and 5, repeating 1, with the event `swing` (user data on the tag).
//! `directions_changed.aseprite` is the same file with `pingpong` made a reverse tag and
//! the event on frame 1 renamed `land`.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::assets::{Anim, AnimDirection, Assets, SpriteSheet, load_aseprite};
use voidlith::sim::actors::Sensed;
use std::path::{Path, PathBuf};

const ART: &str = "tests/assets/directions.aseprite";
const CHANGED: &str = "tests/assets/directions_changed.aseprite";

fn small() -> GfxConfig {
    GfxConfig { virtual_size: (32, 32), guard: 0, max_sprites: 64, max_particles: 16, ..Default::default() }
}

fn sheet() -> SpriteSheet {
    let mut h = Headless::new(small(), 1).unwrap();
    load_aseprite(&mut h.renderer, ART, Pivot::TopLeft).unwrap()
}

/// The frame shown first, then after each of `ticks` ticks of 100 ms.
fn frames(sheet: &SpriteSheet, tag: &str, ticks: usize) -> Vec<u16> {
    let mut anim = sheet.tag(tag);
    let mut seen = vec![anim.frame];
    for _ in 0..ticks {
        anim.tick(sheet, 100.0);
        seen.push(anim.frame);
    }
    seen
}

fn events(anim: &Anim, sheet: &SpriteSheet) -> Vec<String> {
    anim.events(sheet).map(str::to_string).collect()
}

#[test]
fn the_file_gives_each_tag_its_direction_repeat_and_event() {
    let sheet = sheet();
    let tag = |name: &str| sheet.tags.iter().find(|t| t.name == name).unwrap().clone();
    assert_eq!(tag("forward").direction, AnimDirection::Forward);
    assert_eq!(tag("reverse").direction, AnimDirection::Reverse);
    assert_eq!(tag("pingpong").direction, AnimDirection::PingPong);
    // Aseprite 1.3's direction 3, which the `asefile` reader alone refuses.
    assert_eq!(tag("pingpong_reverse").direction, AnimDirection::PingPongReverse);
    assert_eq!((tag("twice_back").repeat, tag("forward").repeat), (2, 0));
    assert_eq!((tag("once").from, tag("once").to, tag("once").repeat), (4, 5, 1));
    assert_eq!(tag("once").event.as_deref(), Some("swing"));
    assert_eq!(tag("forward").event, None);
    assert_eq!(sheet.events, vec![(1, "step".to_string()), (2, "hit".to_string())]);
}

#[test]
fn each_direction_plays_its_frames_in_aseprites_order() {
    let sheet = sheet();
    assert_eq!(frames(&sheet, "forward", 5), [0, 1, 2, 3, 0, 1]);
    assert_eq!(frames(&sheet, "reverse", 5), [3, 2, 1, 0, 3, 2]);
    // The turning frames are not shown twice.
    assert_eq!(frames(&sheet, "pingpong", 9), [0, 1, 2, 3, 2, 1, 0, 1, 2, 3]);
    assert_eq!(frames(&sheet, "pingpong_reverse", 9), [3, 2, 1, 0, 1, 2, 3, 2, 1, 0]);
    // The whole sheet, as before tags had directions.
    let mut all = sheet.all();
    for _ in 0..6 {
        all.tick(&sheet, 100.0);
    }
    assert_eq!((all.frame, all.finished()), (0, false));
}

#[test]
fn a_tag_that_repeats_stops_on_its_last_frame_and_says_finished() {
    let sheet = sheet();
    // Repeat 1: one pass, then it stops on 5 once 5 has been shown for its 100 ms.
    let mut once = sheet.tag("once");
    once.tick(&sheet, 100.0);
    assert_eq!((once.frame, once.finished()), (5, false));
    once.tick(&sheet, 99.0);
    assert_eq!((once.frame, once.finished()), (5, false));
    once.tick(&sheet, 1.0);
    assert_eq!((once.frame, once.finished()), (5, true));
    once.tick(&sheet, 10_000.0);
    assert_eq!((once.frame, once.finished()), (5, true), "it stays");

    // Ping-pong, repeat 2: there and back is two passes, as in Aseprite.
    assert_eq!(frames(&sheet, "twice_back", 9), [0, 1, 2, 3, 2, 1, 0, 0, 0, 0]);
    let mut back = sheet.tag("twice_back");
    back.tick(&sheet, 650.0);
    assert!(!back.finished());
    back.tick(&sheet, 50.0);
    assert!(back.finished());
    // One long tick gets there too.
    let mut long = sheet.tag("twice_back");
    long.tick(&sheet, 5_000.0);
    assert_eq!((long.frame, long.finished()), (0, true));
}

#[test]
fn an_event_is_reported_once_each_time_play_reaches_its_frame() {
    let sheet = sheet();
    let mut anim = sheet.tag("pingpong");
    let mut seen = Vec::new();
    for _ in 0..9 {
        anim.tick(&sheet, 100.0);
        seen.push(events(&anim, &sheet));
    }
    // Frames 1, 2, 3, 2, 1, 0, 1, 2, 3: an event on the way up and on the way back.
    let want: [&[&str]; 9] = [&["step"], &["hit"], &[], &["hit"], &["step"], &[], &["step"], &["hit"], &[]];
    assert_eq!(seen, want.map(|w| w.iter().map(|s| s.to_string()).collect::<Vec<_>>()));

    // A tick of less than a frame reports nothing more.
    anim.tick(&sheet, 10.0);
    assert!(events(&anim, &sheet).is_empty());

    // One advance that skips over frames still reports each of them, each pass: forward
    // over 900 ms enters frames 0 to 3, 0 to 3 and 0 to 1.
    let mut fast = sheet.tag("forward");
    fast.tick(&sheet, 950.0);
    assert_eq!(events(&fast, &sheet), ["step", "hit", "step", "hit", "step"]);

    // The frame an animation starts on is reported by its first tick: reverse starts on
    // 3, then enters 2.
    let mut reverse = sheet.tag("reverse");
    reverse.tick(&sheet, 100.0);
    assert_eq!(events(&reverse, &sheet), ["hit"]);
}

#[test]
fn a_tags_event_is_reported_at_the_start_of_each_pass() {
    let sheet = sheet();
    let mut once = sheet.tag("once");
    once.tick(&sheet, 1.0);
    assert_eq!(events(&once, &sheet), ["swing"]);
    once.tick(&sheet, 100.0);
    assert!(events(&once, &sheet).is_empty(), "frame 5 starts no pass");
    once.tick(&sheet, 1_000.0);
    assert!(once.finished());
    assert!(events(&once, &sheet).is_empty(), "a finished animation reports nothing");
}

#[test]
fn an_animation_that_plays_forever_keeps_its_place_over_a_long_run() {
    let sheet = sheet();
    // Steps are counted in whole cycles, so the frame and the events stay right however
    // long it plays: 100,003 frames of ping-pong over a 6-frame cycle.
    let mut anim = sheet.tag("pingpong");
    for _ in 0..100_003 {
        anim.tick(&sheet, 100.0);
    }
    // Step 100,003 is 100,003 mod 6 = 1 into the cycle 0 1 2 3 2 1.
    assert_eq!(anim.frame, 1);
    assert_eq!(events(&anim, &sheet), ["step"]);
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Makes sure a file just written counts as changed even when the clock did not move.
fn touch(path: &Path, seconds_ahead: u64) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds_ahead);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

#[test]
fn a_saved_change_to_the_file_changes_direction_and_events_while_it_plays() {
    let dir = scratch("anim_directions_reload");
    let path = dir.join("hero.aseprite");
    std::fs::copy(ART, &path).unwrap();
    let mut h = Headless::new(small(), 1).unwrap();
    let mut assets = Assets::default();
    let id = assets.load_sheet(&mut h.renderer, "hero", &path, Pivot::TopLeft).unwrap();

    let mut anim = assets.sheet(id).tag("pingpong");
    anim.tick(assets.sheet(id), 100.0);
    assert_eq!((anim.frame, events(&anim, assets.sheet(id))), (1, vec!["step".to_string()]));

    // Saved as a reverse tag, with the event on frame 1 renamed.
    std::fs::copy(CHANGED, &path).unwrap();
    touch(&path, 2);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    let mut seen = vec![];
    for _ in 0..4 {
        anim.tick(assets.sheet(id), 100.0);
        seen.push((anim.frame, events(&anim, assets.sheet(id))));
    }
    let frames: Vec<u16> = seen.iter().map(|s| s.0).collect();
    let names: Vec<String> = seen.into_iter().flat_map(|s| s.1).collect();
    // It goes on at the same step, now counting down: step 2 of a reverse pass over 0 to 3
    // is frame 1, which has the new name; then 0, 3 and 2, which has `hit`.
    assert_eq!(frames, [1, 0, 3, 2]);
    assert_eq!(names, ["land", "hit"]);
}

// ---- Lua actors ---------------------------------------------------------------------------

#[derive(Clone)]
struct Empty;

impl Empty {
    fn init(_: &mut Ctx) -> Self {
        Empty
    }
}

impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn a_lua_actors_frame_event_hook_runs_for_each_event() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.hot_reload.enabled = false;
    let sheet = h.engine.assets.load_sheet(&mut h.engine.renderer, "hero", ART, Pivot::TopLeft).unwrap();
    // The behaviour counts its events in health, a number Rust can read: a step is 1, a hit
    // 100, a swing 10,000. Once `once` has finished it plays `pingpong`.
    let src = "return {
        spawn = function(self) self:play('once') end,
        frame_event = function(self, name)
            self.health = self.health + (if name == 'step' then 1 elseif name == 'hit' then 100 elseif name == 'swing' then 10000 else 1000000)
        end,
        update = function(self)
            if self.anim_finished then self:play('pingpong') end
        end,
    }";
    h.engine.scripts.load_source("hero", src).unwrap();
    let actor = Actor { sheet: Some(sheet), gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) };
    let id = h.engine.ctx().spawn_scripted("hero", actor).unwrap();
    assert!(h.engine.actors.get(id).unwrap().frame_events, "a behaviour with the hook turns them on");

    // At 60 ticks a second a 100 ms frame lasts 6 ticks. `once` shows 4 from tick 1 (with
    // `swing`) and 5 from tick 7, and finishes at tick 12; at tick 13 the behaviour plays
    // `pingpong`, which enters 0, 1, 2, 3, 2, 1, 0, 1 at ticks 13, 19, ..., 55. Events
    // reach the hook a tick after the step that found them, so by tick 60: three steps
    // (frame 1) and two hits (frame 2).
    for _ in 0..60 {
        h.step();
    }
    assert_eq!(h.engine.scripts.take_errors(), Vec::<String>::new());
    let health = h.engine.actors.get(id).unwrap().health;
    assert_eq!(health, 10_000.0 + 3.0 + 200.0, "one swing, three steps, two hits");

    // Rust reads the same events from `sensed`.
    let mut rust = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    let sheet = rust.engine.assets.load_sheet(&mut rust.engine.renderer, "hero", ART, Pivot::TopLeft).unwrap();
    let mut actor = Actor { sheet: Some(sheet), gravity: 0.0, collides: false, frame_events: true, ..Actor::at(Vec2::ZERO) };
    actor.anim = rust.engine.assets.sheet(sheet).tag("forward");
    let id = rust.engine.actors.spawn(actor).unwrap();
    let mut names = Vec::new();
    // Frames 0, 1, 2, 3, 0, 1, 2 are entered at ticks 1, 7, ..., 37.
    for _ in 0..40 {
        rust.step();
        for e in rust.engine.actors.sensed() {
            if let (true, Sensed::FrameEvent(hook)) = (e.actor == id, e.what) {
                names.push(rust.engine.actors.hook_name(hook).to_string());
            }
        }
    }
    assert_eq!(names, ["step", "hit", "step", "hit"]);
}

// ---- Tags found again by name on a reload (SPEC 17.1) -------------------------------------
//
// `directions_reordered.aseprite`, `directions_added.aseprite` and
// `directions_removed.aseprite` are `directions.aseprite` with its tags in reverse order
// (`once` stays last: Aseprite keeps tags in frame order), with a new tag `intro` (0 to 5)
// before the others, and without `pingpong`. `directions_tags.lua` makes them.

const PLAYED: [&str; 4] = ["reverse", "pingpong", "twice_back", "once"];

/// A game with hot reload on and an actor playing each of `PLAYED` on a copy of
/// `directions.aseprite` in `dir`.
fn playing(dir: &Path) -> (HeadlessGame<Empty>, voidlith::assets::SheetId, Vec<ActorId>) {
    let path = dir.join("hero.aseprite");
    std::fs::copy(ART, &path).unwrap();
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.hot_reload.enabled = true;
    let sheet = h.engine.assets.load_sheet(&mut h.engine.renderer, "hero", &path, Pivot::TopLeft).unwrap();
    let ids = PLAYED
        .iter()
        .map(|tag| {
            let actor = Actor { sheet: Some(sheet), gravity: 0.0, collides: false, anim: h.engine.assets.sheet(sheet).tag(tag), ..Actor::at(Vec2::ZERO) };
            h.engine.actors.spawn(actor).unwrap()
        })
        .collect();
    (h, sheet, ids)
}

/// The name of the tag each actor plays, and the frame it shows.
fn on_tags(h: &HeadlessGame<Empty>, sheet: voidlith::assets::SheetId, ids: &[ActorId]) -> Vec<(String, u16)> {
    let tags = &h.engine.assets.sheet(sheet).tags;
    ids.iter()
        .map(|&id| {
            let anim = h.engine.actors.get(id).unwrap().anim;
            (tags.get(anim.tag as usize).map_or("-".to_string(), |t| t.name.clone()), anim.frame)
        })
        .collect()
}

/// Steps a game that saves `edit` over its sheet after 10 ticks, and one that does not, for
/// 70 ticks (the files are checked every 30), and returns both games.
fn reload_beside_control(name: &str, edit: &str) -> ((HeadlessGame<Empty>, voidlith::assets::SheetId, Vec<ActorId>), (HeadlessGame<Empty>, voidlith::assets::SheetId, Vec<ActorId>)) {
    let (mut edited, mut control) = (playing(&scratch(&format!("{name}_edited"))), playing(&scratch(&format!("{name}_control"))));
    for tick in 0..70 {
        if tick == 10 {
            let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}_edited")).join("hero.aseprite");
            std::fs::copy(edit, &path).unwrap();
            touch(&path, 2);
        }
        edited.0.step();
        control.0.step();
    }
    (edited, control)
}

#[test]
fn a_reload_with_the_tags_reordered_keeps_each_actor_on_its_tag_and_time() {
    let ((e, es, eids), (c, cs, cids)) = reload_beside_control("retag_reordered", "tests/assets/directions_reordered.aseprite");
    assert_eq!(e.engine.assets.sheet(es).tags[0].name, "twice_back", "the file was reloaded");
    assert_eq!(on_tags(&e, es, &eids), on_tags(&c, cs, &cids));
    assert_eq!(on_tags(&e, es, &eids).iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), PLAYED);
}

#[test]
fn a_reload_with_a_tag_added_before_them_keeps_each_actor_on_its_tag_and_time() {
    let ((e, es, eids), (c, cs, cids)) = reload_beside_control("retag_added", "tests/assets/directions_added.aseprite");
    assert_eq!(e.engine.assets.sheet(es).tags[0].name, "intro", "the file was reloaded");
    assert_eq!(on_tags(&e, es, &eids), on_tags(&c, cs, &cids));
    assert_eq!(e.engine.assets.errors(), &[] as &[String]);
}

#[test]
fn a_reload_without_an_actors_tag_moves_it_to_the_first_tag_and_reports_the_name() {
    let ((mut e, es, eids), (c, cs, cids)) = reload_beside_control("retag_removed", "tests/assets/directions_removed.aseprite");
    let (edited, control) = (on_tags(&e, es, &eids), on_tags(&c, cs, &cids));
    // The others carry on as before; the one on `pingpong` plays `forward` from the same
    // step: 70 ticks of 100 ms frames at 60 a second is step 11, frame 11 mod 4 = 3.
    for i in [0, 2, 3] {
        assert_eq!(edited[i], control[i], "{}", PLAYED[i]);
    }
    assert_eq!(edited[1], ("forward".to_string(), 3));
    let errors = e.engine.assets.take_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("`hero`") && errors[0].contains("`pingpong`") && errors[0].contains("`forward`"), "{}", errors[0]);
}

/// A game with hot reload on and two Lua actors on a copy of `directions.aseprite` in `dir`:
/// one plays `twice_back` once when it spawns, one plays `pingpong` on every update.
fn lua_playing(dir: &Path) -> (HeadlessGame<Empty>, voidlith::assets::SheetId, Vec<ActorId>) {
    let path = dir.join("hero.aseprite");
    std::fs::copy(ART, &path).unwrap();
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.hot_reload.enabled = true;
    let sheet = h.engine.assets.load_sheet(&mut h.engine.renderer, "hero", &path, Pivot::TopLeft).unwrap();
    h.engine.scripts.load_source("once", "return { spawn = function(self) self:play('twice_back') end }").unwrap();
    h.engine.scripts.load_source("always", "return { update = function(self) self:play('pingpong') end }").unwrap();
    let ids = ["once", "always"]
        .iter()
        .map(|script| {
            let actor = Actor { sheet: Some(sheet), gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) };
            h.engine.ctx().spawn_scripted(script, actor).unwrap()
        })
        .collect();
    (h, sheet, ids)
}

#[test]
fn lua_actors_playing_a_tag_by_name_keep_playing_it_across_a_reload() {
    for (name, edit) in [("reordered", "tests/assets/directions_reordered.aseprite"), ("added", "tests/assets/directions_added.aseprite")] {
        let dirs = (scratch(&format!("lua_retag_{name}_edited")), scratch(&format!("lua_retag_{name}_control")));
        let ((mut e, es, eids), (mut c, cs, cids)) = (lua_playing(&dirs.0), lua_playing(&dirs.1));
        let mut seen = (vec![], vec![]);
        for tick in 0..80 {
            if tick == 10 {
                std::fs::copy(edit, dirs.0.join("hero.aseprite")).unwrap();
                touch(&dirs.0.join("hero.aseprite"), 2);
            }
            e.step();
            c.step();
            seen.0.push(on_tags(&e, es, &eids));
            seen.1.push(on_tags(&c, cs, &cids));
        }
        assert_eq!(e.engine.scripts.take_errors(), Vec::<String>::new());
        assert_ne!(e.engine.assets.sheet(es).tags[0].name, "forward", "{name}: the file was reloaded");
        assert_eq!(seen.0, seen.1, "{name}: the same tags and frames on every tick");
        assert_eq!(seen.0[79].iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["twice_back", "pingpong"]);
    }
}

#[test]
fn runs_and_rewinds_across_a_reload_that_moves_tags_stay_deterministic() {
    let dirs = (scratch("retag_hash_a"), scratch("retag_hash_b"));
    let (mut a, _, _) = playing(&dirs.0);
    let (mut b, _, _) = playing(&dirs.1);
    let mut ring = voidlith::sim::Rewind::new(200);
    let mut seen = Vec::new();
    for tick in 0..90 {
        if tick == 10 {
            for dir in [&dirs.0, &dirs.1] {
                std::fs::copy("tests/assets/directions_removed.aseprite", dir.join("hero.aseprite")).unwrap();
                touch(&dir.join("hero.aseprite"), 2);
            }
        }
        a.engine.record(&mut ring);
        seen.push(a.engine.state_hash());
        a.step();
        b.step();
        assert_eq!(a.engine.state_hash(), b.engine.state_hash(), "two runs alike at tick {tick}");
    }
    assert!(a.engine.assets.take_errors().iter().any(|e| e.contains("`pingpong`")), "the reload moved an actor");
    // The reload ran at the poll of tick 30; back to after it and on again.
    assert_eq!(a.engine.rewind(&mut ring, 50), Ok(50));
    assert_eq!(a.engine.state_hash(), seen[50]);
    for (i, expected) in seen.iter().enumerate().skip(51) {
        a.step();
        assert_eq!(a.engine.state_hash(), *expected, "at tick {i}");
    }
}
