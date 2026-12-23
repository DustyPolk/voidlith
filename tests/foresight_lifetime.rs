//! Foresight's film through what ends it and what records it (SPEC.md section 6).
//!
//! Every test drives a real game by its keys through the headless runner and checks what a
//! game author, a player or a tool can observe: the read-only view of the film, the real
//! world after a release, the state hash, the error, a save, a clip's pictures, a Bug
//! Report's replay.
//!
//! - When it ends: a restore, a rewind, a loaded save, a level entered, a terrain made anew
//!   or removed each end the film, and a game that goes on asking gets a film of the world
//!   as it now is. A time bubble set in the hold does the same, and a wind that turns does not.
//! - The error for a film asked for outside a hold goes some seconds after the last mistake.
//! - Recordings: a recorded session replays to the same hash at every frame; a snapshot
//!   taken in a hold restores and commits as before; saves made with and without a film are
//!   equal; a clip that includes a film shows the live pictures, also when a checkpoint was
//!   due in the hold; a Bug Report made in a film replays to the same state and film.
//! - Rolling checkpoints wait for a film as they wait for time held going back and for the
//!   time controls' pause, and do not wait in a hold with no film.

#![cfg(all(feature = "foresight", feature = "save", feature = "rewind"))]

use voidlith::engine::Snapshot;
use voidlith::engine::foresight::{End, Playback, Tuning};
use voidlith::headless::HeadlessGame;
use voidlith::input::InputLog;
use voidlith::prelude::*;
use voidlith::save::{from_json, to_json};
use voidlith::sim::StateHash;
use voidlith::sim::bubbles::BubbleShape;
use serde::{Deserialize, Serialize};

const W: u32 = 128;
const H: u32 = 72;
/// The film's length in future ticks.
const TICKS: u32 = 40;
/// Where the game aims first: the floor of the water tank.
const AIM: [i32; 2] = [36, 40];
/// The map of a level whose terrain is one of its tile layers: 48 by 16 pixels of ground.
#[cfg(feature = "tiled")]
const GROUND: &str = "tests/assets/tiled/terrain/ground.tmj";

/// A tank of water on legs, a column of sand in the air, and a floor.
fn scene(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let rock = Some(([96, 84, 74, 255], Material::Rock));
    if y >= 62 {
        rock
    } else if (20..52).contains(&x) && (18..42).contains(&y) {
        if x < 23 || x >= 49 || y >= 39 { rock } else { Some(([40, 110, 220, 255], Material::Water)) }
    } else if (90..104).contains(&x) && (4..50).contains(&y) {
        Some(([220, 190, 110, 255], Material::Sand))
    } else {
        None
    }
}

/// Another terrain: sand where the first has its tank, over the same floor.
fn other_scene(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    if y >= 62 {
        Some(([96, 84, 74, 255], Material::Rock))
    } else if (20..52).contains(&x) && (30..62).contains(&y) {
        Some(([220, 190, 110, 255], Material::Sand))
    } else {
        None
    }
}

/// The action: a blast at the aim.
fn blast(world: &mut World, aim: &IVec2, _: &Tuning) {
    if let Some(t) = world.terrain.as_mut() {
        t.explode(aim.as_vec2(), 7.0, 120, |_| {});
    }
}

/// The film waits two held ticks, plays 40 future ticks at four a held tick, holds its last
/// frame for 12 held ticks, shows the present for 6 and plays again.
fn play() -> Playback {
    let mut play = Playback::ticks(TICKS);
    (play.speed, play.rest, play.end) = (4, 2, End::Loop { hold: 12, gap: 6 });
    play
}

/// A game played by its keys. Space holds the world, aims and asks for the film; A and D
/// move the aim; letting Space go commits, or cancels with C down, and with H down the
/// commit is followed by a hit-stop. In any tick: R turns time back while it is down, T makes
/// the terrain anew, X removes it, G digs a hole in it, L enters a level, B sets a time bubble
/// at the aim, and E asks for a film whether the world is held or not.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Aimer {
    aim: [i32; 2],
    holding: bool,
    /// Whether it asks for films. The twin that never asks is otherwise the same game, so
    /// this is not part of what it saves.
    #[serde(skip)]
    films: bool,
}

impl Aimer {
    fn init(ctx: &mut Ctx, films: bool) -> Aimer {
        ctx.world.create_terrain(W, H, Vec2::ZERO, 10).generate_materials(scene);
        Aimer { aim: AIM, holding: false, films }
    }
}

impl Game for Aimer {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.input.key_down(Key::R) {
            ctx.time.rewinding(true);
        }
        if ctx.input.key_pressed(Key::T) {
            ctx.world.create_terrain(W, H, Vec2::ZERO, 10).generate_materials(other_scene);
        }
        if ctx.input.key_pressed(Key::X) {
            ctx.world.terrain = None;
        }
        if ctx.input.key_pressed(Key::G)
            && let Some(terrain) = ctx.world.terrain.as_mut()
        {
            terrain.explode(Vec2::new(70.0, 64.0), 5.0, 0, |_| {});
        }
        #[cfg(feature = "tiled")]
        if ctx.input.key_pressed(Key::L) {
            ctx.enter_level(GROUND, "").unwrap();
            self.aim = [24, 18];
        }
        if ctx.input.key_pressed(Key::B) {
            ctx.time.bubble(1, BubbleShape::circle(IVec2::from(self.aim).as_vec2(), 40.0), 0.25);
        }
        let aim = IVec2::from(self.aim);
        if ctx.input.key_down(Key::Space) {
            ctx.time.pause_world(true);
            self.holding = true;
            self.aim[0] += 2 * ctx.input.axis(Key::A, Key::D) as i32;
            if self.films {
                ctx.foresee(blast, IVec2::from(self.aim), play());
            }
        } else if self.holding {
            self.holding = false;
            if !ctx.input.key_down(Key::C) {
                ctx.commit_foresight(blast, aim);
                if ctx.input.key_down(Key::H) {
                    ctx.time.hitstop(6);
                }
            }
            ctx.time.pause_world(false);
        } else if ctx.input.key_down(Key::E) && self.films {
            ctx.foresee(blast, aim, play());
        }
    }

    fn while_rewinding(&mut self, ctx: &mut Ctx) {
        if !ctx.input.key_down(Key::R) {
            ctx.time.rewinding(false);
        }
    }

    fn draw(&self, _: &mut Frame) {}

    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(Some(to_json(self)?))
    }

    fn load_state(&mut self, _: &str, bytes: &[u8]) -> Result<(), String> {
        *self = Aimer { films: self.films, ..from_json(bytes)? };
        Ok(())
    }
}

fn game(films: bool) -> HeadlessGame<Aimer> {
    game_keeping(films, 240)
}

/// A game that can turn time back by `rewind` ticks.
fn game_keeping(films: bool, rewind: usize) -> HeadlessGame<Aimer> {
    let mut cfg = Config::new("foresight lifetime");
    cfg.save_version = "aimer-1".into();
    cfg.gfx = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 4096, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, move |ctx| Aimer::init(ctx, films)).unwrap();
    // In `setup`, so that the engine that draws a clip keeps what this one keeps.
    h.engine.setup(move |e| {
        e.world.keep_edits(1 << 18);
        e.keep_rewind(rewind);
    });
    h
}

const KEYS: [Key; 12] = [Key::Space, Key::A, Key::D, Key::C, Key::H, Key::R, Key::T, Key::X, Key::G, Key::L, Key::B, Key::E];

/// Holds down `down` and lets every other key of the game go.
fn press(h: &mut HeadlessGame<Aimer>, down: &[Key]) {
    for key in KEYS {
        h.engine.input.set_key(key, down.contains(&key));
    }
}

/// `frames` frames with `down` held.
fn run(h: &mut HeadlessGame<Aimer>, down: &[Key], frames: u32) {
    press(h, down);
    for _ in 0..frames {
        h.step();
    }
}

/// The world's own state: terrain, tile maps, Moving Solids and the Wave Field.
fn world_hash(w: &World) -> u64 {
    let mut hash = StateHash::new();
    if let Some(t) = &w.terrain {
        t.hash_into(&mut hash);
    }
    for map in &w.tilemaps {
        map.hash_into(&mut hash);
    }
    w.solids.hash_into(&mut hash);
    w.waves.hash_into(&mut hash);
    hash.finish()
}

/// The film as a tool sees it: the future tick it has reached, whether it is shown, and its
/// world.
fn film(h: &HeadlessGame<Aimer>) -> Option<(u32, bool, u64)> {
    h.engine.foresight_film().map(|v| (v.tick, v.shown, world_hash(v.world)))
}

/// The promise, for the world as it now is: with Space held until a film has reached its
/// end, then let go, the real world after as many moving ticks is the world the film showed.
/// Returns the film's last world and the frozen one.
fn assert_promise(h: &mut HeadlessGame<Aimer>, with: &[Key], why: &str) -> (u64, u64) {
    press(h, &[Key::Space]);
    let mut end = None;
    for _ in 0..120 {
        h.step();
        if let Some((tick, true, world)) = film(h)
            && tick == TICKS
        {
            end = Some(world);
            break;
        }
    }
    let shown = end.unwrap_or_else(|| panic!("{why}: asked for in a hold, no film reached its end"));
    let frozen = world_hash(&h.engine.world);
    // The commit, in a tick that is still held: the world first moves in the next.
    press(h, with);
    h.step();
    press(h, &[]);
    let from = h.engine.time.world_ticks();
    let mut frames = 0;
    while h.engine.time.world_ticks() < from + TICKS as u64 {
        h.step();
        frames += 1;
        assert!(frames < 400, "{why}: the world stopped moving");
    }
    assert_eq!(world_hash(&h.engine.world), shown, "{why}: after the commit the world plays out as the film showed");
    (shown, frozen)
}

/// A game whose sand fell for 30 frames and that was then held for 20 with its film on, with
/// a snapshot and a save of it from frame 20, while the sand was falling.
fn held_with_a_film() -> (HeadlessGame<Aimer>, Snapshot<Aimer>, voidlith::save::WorldSave) {
    let mut h = game(true);
    run(&mut h, &[], 20);
    let (snapshot, save, then) = (h.engine.snapshot(), h.engine.save_world().unwrap(), world_hash(&h.engine.world));
    run(&mut h, &[], 10);
    assert_ne!(world_hash(&h.engine.world), then, "the world moved on after the snapshot: the sand is falling");
    run(&mut h, &[Key::Space], 20);
    assert!(film(&h).is_some_and(|(_, shown, _)| shown), "a film is shown before the cause");
    (h, snapshot, save)
}

// ---- When it ends.

#[test]
fn a_restore_ends_the_film_and_asking_again_films_the_restored_world() {
    let (mut h, snapshot, _) = held_with_a_film();
    h.engine.restore(&snapshot).unwrap();
    assert!(film(&h).is_none(), "the film was of a world that is gone: it is not shown, before any tick");
    // The restored world is not held: its frame is the one a game that never asked draws.
    let mut quiet = game(false);
    run(&mut quiet, &[], 20);
    h.render();
    assert!(h.engine.renderer.read_final() == quiet.engine.renderer.read_final(), "the frame after the restore is the restored world's: not cold, and with no film");
    let (shown, frozen) = assert_promise(&mut h, &[], "after a restore");
    assert_ne!(shown, frozen, "the film showed a blast");
}

/// A snapshot taken in a hold and restored in the same hold, after the game dug in the held
/// world: the world's clock and its terrain are the same, and the world is another.
#[test]
fn a_restore_in_the_hold_the_snapshot_was_taken_in_ends_the_film() {
    let (mut h, _, _) = held_with_a_film();
    let (snapshot, frozen) = (h.engine.snapshot(), world_hash(&h.engine.world));
    run(&mut h, &[Key::Space, Key::G], 1);
    assert_ne!(world_hash(&h.engine.world), frozen, "the game dug in the held world");
    run(&mut h, &[Key::Space], 30);
    assert!(film(&h).is_some_and(|(_, shown, _)| shown), "a film of the world with the hole in it is shown");
    h.engine.restore(&snapshot).unwrap();
    assert_eq!(world_hash(&h.engine.world), frozen, "the restore took the hole away");
    assert!(film(&h).is_none(), "the film was of a world that is gone: it is not shown, before any tick");
    assert_promise(&mut h, &[], "after a restore in the hold");
}

#[test]
fn a_loaded_save_ends_the_film_and_asking_again_films_the_loaded_world() {
    let (mut h, _, save) = held_with_a_film();
    h.engine.load_world(&save).unwrap();
    assert!(film(&h).is_none(), "the film was of a world that is gone: it is not shown, before any tick");
    assert_promise(&mut h, &[], "after a load");
}

/// A world with no terrain, saved and loaded in one hold: nothing of the world's clock or
/// of a terrain tells the loaded world from the one the film was of, and it is another.
#[test]
fn a_save_loaded_in_the_hold_it_was_made_in_ends_the_film_of_a_world_with_no_terrain() {
    let mut h = game(true);
    run(&mut h, &[Key::X], 1);
    run(&mut h, &[Key::Space], 12);
    let save = h.engine.save_world().unwrap();
    run(&mut h, &[Key::Space], 8);
    assert!(h.engine.foresight_film().is_some_and(|v| v.shown && v.world.terrain.is_none()), "a film of the world with no terrain is shown");
    h.engine.load_world(&save).unwrap();
    assert!(film(&h).is_none(), "the film ended with the load");
    run(&mut h, &[Key::Space], 12);
    assert!(film(&h).is_some(), "and the game, asking in a hold again, has a film again");
}

#[test]
fn time_held_going_back_ends_the_film_and_asking_again_films_the_earlier_world() {
    let (mut h, _, _) = held_with_a_film();
    // Back past the start of the hold, to a world that was still falling.
    let held_at = h.engine.time.tick;
    run(&mut h, &[Key::Space, Key::R], 35);
    assert!(film(&h).is_none() && h.engine.time.tick < held_at - 25, "time went back to tick {} with no film", h.engine.time.tick);
    assert_promise(&mut h, &[], "after a rewind");
}

#[cfg(feature = "tiled")]
#[test]
fn entering_a_level_ends_the_film_and_asking_again_films_the_level() {
    let (mut h, _, _) = held_with_a_film();
    run(&mut h, &[Key::Space, Key::L], 1);
    assert_eq!(h.engine.world.terrain.as_ref().unwrap().size(), (48, 16), "the level's terrain is the world now");
    assert!(film(&h).is_none(), "the film of the world that was left has ended");
    let (shown, frozen) = assert_promise(&mut h, &[], "in the level entered");
    assert_ne!(shown, frozen, "the film showed a blast in the level's ground");
}

#[test]
fn a_terrain_made_anew_ends_the_film_and_asking_again_films_the_new_terrain() {
    let (mut h, _, _) = held_with_a_film();
    run(&mut h, &[Key::Space, Key::T], 1);
    assert!(film(&h).is_none(), "the film of the terrain that was replaced has ended");
    let (shown, frozen) = assert_promise(&mut h, &[], "on the new terrain");
    assert_ne!(shown, frozen, "the film showed a blast in the new terrain");
}

#[test]
fn a_terrain_removed_ends_the_film_and_asking_again_films_a_world_without_one() {
    let (mut h, _, _) = held_with_a_film();
    run(&mut h, &[Key::Space, Key::X], 1);
    assert!(film(&h).is_none(), "the film of the terrain that was removed has ended");
    run(&mut h, &[Key::Space], 6);
    assert!(h.engine.foresight_film().is_some_and(|v| v.shown && v.world.terrain.is_none()), "the film asked for again is of the world as it is: no terrain");
    assert_promise(&mut h, &[], "with no terrain");
}

/// The time bubbles are part of what the frozen world is run with: a film made before one
/// was set would show the world at another speed than the commit plays it.
#[test]
fn a_time_bubble_set_in_a_hold_starts_the_film_again_at_the_bubbles_speed() {
    let (mut h, _, _) = held_with_a_film();
    let (mut without, _, _) = held_with_a_film();
    run(&mut h, &[Key::Space, Key::B], 1);
    assert!(film(&h).is_none(), "the film made without the bubble has ended");
    let (slowed, _) = assert_promise(&mut h, &[], "in a time bubble set in the hold");
    let (full_speed, _) = assert_promise(&mut without, &[], "with no bubble");
    assert_ne!(slowed, full_speed, "the bubble slows what the film shows");
}

/// The wind is not part of what a film is of: a game may turn it in a hold, tick after tick,
/// and a film that started again each time would never be seen. Each showing takes the wind
/// it starts in.
#[test]
fn a_wind_that_turns_in_a_hold_leaves_the_film_running() {
    let (mut h, _, _) = held_with_a_film();
    run(&mut h, &[Key::C], 1);
    run(&mut h, &[Key::Space], 5);
    let reached = film(&h).map(|(tick, _, _)| tick);
    assert_eq!(reached, Some(12), "three held ticks of the film have played");
    h.engine.renderer.settings.wind = Vec2::new(0.5, 0.0);
    run(&mut h, &[Key::Space], 1);
    assert_eq!(film(&h).map(|(tick, _, _)| tick), Some(16), "the film plays on in the tick after the wind turned");
}

/// Hit-stop after a commit: the world stands still for it, and then plays out as shown.
#[test]
fn a_commit_followed_by_a_hit_stop_plays_out_as_the_film_showed() {
    let (mut h, _, _) = held_with_a_film();
    let ticks_before = h.engine.time.tick;
    let moved_before = h.engine.time.world_ticks();
    let (shown, frozen) = assert_promise(&mut h, &[Key::H], "with a hit-stop after the commit");
    assert_ne!(shown, frozen);
    let (ticks, moved) = (h.engine.time.tick - ticks_before, h.engine.time.world_ticks() - moved_before);
    assert_eq!(moved, TICKS as u64, "the world moved once for each of the film's ticks");
    assert!(ticks > moved, "{ticks} ticks ran `update` for {moved} that moved the world: the rest were held");
}

/// A cancelled hold leaves the game that asked as the game that never did, and a later hold
/// films the world as it then is.
#[test]
fn a_cancel_leaves_the_world_and_a_later_hold_films_it_as_it_then_is() {
    let (mut h, _, _) = held_with_a_film();
    let mut quiet = game(false);
    run(&mut quiet, &[], 30);
    run(&mut quiet, &[Key::Space], 20);
    run(&mut h, &[Key::C], 1);
    run(&mut quiet, &[Key::C], 1);
    assert!(film(&h).is_none(), "a cancelled hold has no film");
    for frame in 0..40 {
        run(&mut h, &[], 1);
        run(&mut quiet, &[], 1);
        assert_eq!(h.engine.state_hash(), quiet.engine.state_hash(), "frame {frame} after the cancel: the game that asked is the game that did not");
    }
    assert_promise(&mut h, &[], "in a second hold");
}

// ---- Errors.

/// White pixels in the top rows of what the player sees, where the error is written.
fn white(h: &HeadlessGame<Aimer>) -> usize {
    h.read_output().2.chunks_exact(4).take(W as usize * 20).filter(|p| p[..3] == [255, 255, 255]).count()
}

#[test]
fn the_error_for_a_film_asked_for_outside_a_hold_goes_four_seconds_after_the_last_mistake() {
    let mut h = game(true);
    let mut quiet = game(false);
    run(&mut h, &[Key::E], 3);
    run(&mut quiet, &[Key::E], 3);
    assert!(h.engine.foresight_error().is_some_and(|e| e.contains("NOT HELD")) && film(&h).is_none());
    assert!(white(&h) > 100 && white(&quiet) == 0, "the error is on screen: {} white pixels against {}", white(&h), white(&quiet));
    // The game stops making the mistake. The error stays long enough to be read.
    for tick in 1..240 {
        run(&mut h, &[], 1);
        run(&mut quiet, &[], 1);
        assert!(h.engine.foresight_error().is_some(), "{tick} ticks after the last mistake the error is still shown");
        assert_eq!(h.engine.state_hash(), quiet.engine.state_hash(), "and the game goes on as if it had not asked");
    }
    run(&mut h, &[], 1);
    assert!(h.engine.foresight_error().is_none() && white(&h) == 0, "240 ticks after the last mistake the error is gone, from the screen too");
    // The same mistake again is said again, and a film asked for in a hold takes it away at once.
    run(&mut h, &[Key::E], 1);
    assert!(h.engine.foresight_error().is_some());
    run(&mut h, &[Key::Space], 1);
    assert!(h.engine.foresight_error().is_none(), "a tick that asks in a hold has no error");
    assert_promise(&mut h, &[], "after an error");
}

// ---- Recordings.

/// The keys of frame `frame` of a session: the world falls, is held from frame 130 with the
/// aim moved at 200, and the blast is committed at `release`.
fn session(frame: u64, release: u64) -> &'static [Key] {
    match frame {
        200..203 => &[Key::Space, Key::D],
        130.. if frame < release => &[Key::Space],
        _ => &[],
    }
}

#[test]
fn a_recorded_session_with_a_film_and_a_commit_replays_to_the_same_hash_at_every_frame() {
    let mut h = game(true);
    let mut quiet = game(false);
    h.engine.record_input(512);
    let mut seen = Vec::new();
    let mut shown = 0;
    for frame in 0..330 {
        run(&mut h, session(frame, 260), 1);
        run(&mut quiet, session(frame, 260), 1);
        assert_eq!(h.engine.state_hash(), quiet.engine.state_hash(), "frame {frame}: the session with films is the session without");
        shown += u32::from(film(&h).is_some_and(|(_, shown, _)| shown));
        seen.push((h.engine.state_hash(), h.engine.game.clone(), film(&h)));
    }
    assert!(shown > 60, "the film was shown in {shown} frames of the session");
    let log = h.engine.stop_recording().unwrap();
    let mut replay = game(true);
    replay.engine.play_input(InputLog::from_bytes(&log.to_bytes()).unwrap());
    for (frame, expected) in seen.iter().enumerate() {
        replay.step();
        assert_eq!((replay.engine.state_hash(), replay.engine.game.clone(), film(&replay)), *expected, "frame {frame} of the replay: the state, the game and the film it shows");
    }
}

#[test]
fn a_snapshot_taken_in_a_hold_restores_and_commits_as_before() {
    let mut h = game(true);
    for frame in 0..180 {
        run(&mut h, session(frame, 230), 1);
    }
    assert!(film(&h).is_some(), "the snapshot is taken with a film on");
    let snapshot = h.engine.snapshot();
    let mut first = Vec::new();
    for frame in 180..300 {
        run(&mut h, session(frame, 230), 1);
        first.push((h.engine.state_hash(), h.engine.game.clone()));
    }
    h.engine.restore(&snapshot).unwrap();
    assert!(film(&h).is_none(), "the film ends with the restore");
    let mut filmed = 0;
    for frame in 180..300 {
        run(&mut h, session(frame, 230), 1);
        filmed += u32::from(film(&h).is_some());
        assert_eq!((h.engine.state_hash(), h.engine.game.clone()), first[frame as usize - 180], "frame {frame}, played again from the snapshot");
    }
    assert!(filmed > 30, "and the game, still asking, had a film again in {filmed} frames");
}

#[test]
fn saves_made_with_and_without_a_film_hold_the_same_state() {
    let mut with = game(true);
    let mut without = game(false);
    for frame in 0..180 {
        run(&mut with, session(frame, 230), 1);
        run(&mut without, session(frame, 230), 1);
    }
    assert!(film(&with).is_some_and(|(_, shown, _)| shown) && film(&without).is_none(), "one game shows a film and the other never asked");
    let (a, b) = (with.engine.save_world().unwrap(), without.engine.save_world().unwrap());
    assert!(a.cpu == b.cpu, "the deterministic state of the two saves is the same");
    assert_eq!(a.game_state, b.game_state);
    // Loaded into a fresh game, the save made with a film on goes on as the game it was made in.
    let mut loaded = game(true);
    loaded.engine.load_world(&a).unwrap();
    for frame in 180..300 {
        run(&mut with, session(frame, 230), 1);
        run(&mut loaded, session(frame, 230), 1);
        assert_eq!(loaded.engine.state_hash(), with.engine.state_hash(), "frame {frame} after the load");
    }
    assert_eq!(world_hash(&loaded.engine.world), world_hash(&with.engine.world));
}

#[cfg(feature = "clips")]
fn out_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[cfg(feature = "clips")]
fn read_png(path: &std::path::Path) -> Vec<u8> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    buf
}

/// The hold of this session lasts from frame 130 to 500. Checkpoints are due every 120
/// ticks: the one at 120 is taken, and those due at 240 and 360 fall in the hold. The clip's
/// first frame, at 322, is in the hold too. The game keeps no rewind: a clip is drawn from
/// a checkpoint a rewind's reach before its first frame, which here is the frame itself.
#[cfg(feature = "clips")]
#[test]
fn a_clip_with_a_film_matches_the_live_pictures_when_checkpoints_were_due_in_the_hold() {
    let mut h = game_keeping(true, 0);
    h.engine.clips.dir = out_dir("foresight_clip");
    h.engine.keep_clips(4);
    let (end, release) = (560u64, 500);
    let first = end - 238;
    let (mut live, mut films) = (Vec::new(), 0);
    for frame in 0..end {
        run(&mut h, session(frame, release), 1);
        let at = h.engine.time.played();
        if at >= first && (at - first).is_multiple_of(2) {
            films += u32::from(film(&h).is_some_and(|(_, shown, _)| shown));
            live.push((at, h.engine.renderer.read_final().2));
        }
    }
    assert!(films > 40 && live.len() == 120, "{films} of the clip's {} frames show the film", live.len());
    h.engine.save_clip(4.0).unwrap();
    assert_eq!(h.engine.last_clip_checkpoint_tick(), Some(120), "the clip is drawn from the checkpoint before the hold");
    let clip = h.engine.wait_for_clip().unwrap().unwrap();
    assert_eq!(clip.frames, 120);
    for (index, (at, picture)) in live.iter().enumerate() {
        let drawn = read_png(&clip.folder.join(format!("{index:04}.png")));
        let differ = picture.chunks_exact(4).zip(drawn.chunks_exact(4)).filter(|(a, b)| a != b).count();
        assert_eq!(differ, 0, "frame {index} of the clip (tick {at}) is not the picture the game showed: {differ} pixels differ");
    }
}

#[cfg(feature = "bugs")]
#[test]
fn a_bug_report_made_in_a_film_replays_to_the_same_state_and_the_same_film() {
    let mut h = game(true);
    h.engine.keep_bugs(4);
    for frame in 0..420 {
        run(&mut h, session(frame, 500), 1);
    }
    let seen = film(&h);
    assert!(seen.is_some_and(|(tick, shown, _)| shown && tick > 0), "the report is made while the film is shown: {seen:?}");
    let report = h.engine.capture_bug_report().unwrap();
    assert_eq!(report.diagnostics.checkpoint_played, 120, "the report starts from the checkpoint before the hold");
    let mut replay = game(true);
    assert_eq!(replay.engine.replay_bug_report(&report).unwrap(), 420);
    assert_eq!(replay.engine.state_hash(), h.engine.state_hash(), "the replay reaches the state the report was made in");
    assert_eq!(replay.engine.game, h.engine.game);
    assert_eq!(film(&replay), seen, "and shows the film the player saw: its tick and its world");
    // Both go on to the same commit.
    for frame in 420..560 {
        run(&mut h, session(frame, 500), 1);
        run(&mut replay, session(frame, 500), 1);
        assert_eq!(replay.engine.state_hash(), h.engine.state_hash(), "frame {frame} after the report");
    }
}

// ---- Rolling checkpoints wait: each reason they wait for keeps its own.

/// The tick of the newest rolling checkpoint, once one is done.
#[cfg(feature = "bugs")]
fn newest_checkpoint(h: &mut HeadlessGame<Aimer>) -> Option<u64> {
    (h.engine.checkpoint_count() > 0).then(|| h.engine.capture_bug_report().unwrap().diagnostics.checkpoint_played)
}

/// A game that keeps checkpoints every 120 ticks and has played 110.
#[cfg(feature = "bugs")]
fn before_a_checkpoint(films: bool) -> HeadlessGame<Aimer> {
    let mut h = game(films);
    h.engine.keep_bugs(4);
    run(&mut h, &[], 110);
    assert_eq!(h.engine.checkpoint_count(), 0, "the first checkpoint is due at 120");
    h
}

#[cfg(feature = "bugs")]
#[test]
fn a_checkpoint_due_in_a_film_waits_for_the_film_to_end() {
    let mut h = before_a_checkpoint(true);
    run(&mut h, &[Key::Space], 50);
    assert!(film(&h).is_some() && h.engine.time.played() == 160);
    assert_eq!(newest_checkpoint(&mut h), None, "no checkpoint is taken while a film is asked for");
    run(&mut h, &[], 8);
    assert_eq!(newest_checkpoint(&mut h), Some(161), "it is taken at the tick that ended the film");
}

#[cfg(feature = "bugs")]
#[test]
fn a_checkpoint_due_in_a_hold_with_no_film_does_not_wait() {
    let mut h = before_a_checkpoint(false);
    run(&mut h, &[Key::Space], 50);
    assert_eq!(newest_checkpoint(&mut h), Some(120), "a held world with no film is saved when the checkpoint is due");
}

#[cfg(feature = "bugs")]
#[test]
fn a_checkpoint_due_while_time_is_held_going_back_still_waits() {
    let mut h = before_a_checkpoint(false);
    run(&mut h, &[Key::R], 40);
    assert!(h.engine.time.played() == 150 && h.engine.time.tick < 80, "time went back for 40 ticks played");
    assert_eq!(newest_checkpoint(&mut h), None, "no checkpoint is taken while time is held going back");
    run(&mut h, &[], 8);
    assert!(newest_checkpoint(&mut h).is_some_and(|at| (150..=152).contains(&at)), "it is taken once time runs forward: {:?}", newest_checkpoint(&mut h));
}

#[cfg(feature = "bugs")]
#[test]
fn a_checkpoint_due_while_the_time_controls_pause_still_waits() {
    let mut h = before_a_checkpoint(false);
    h.engine.enable_time_controls(300);
    h.engine.pause();
    for _ in 0..20 {
        h.engine.step_tick();
        run(&mut h, &[], 1);
    }
    assert_eq!(h.engine.time.played(), 130, "stepped past the tick the checkpoint is due at, paused");
    run(&mut h, &[], 8);
    assert_eq!(newest_checkpoint(&mut h), None, "no checkpoint is taken while the time controls pause the game");
    h.engine.resume();
    run(&mut h, &[], 8);
    assert!(newest_checkpoint(&mut h).is_some_and(|at| (130..=132).contains(&at)), "it is taken once the game goes on: {:?}", newest_checkpoint(&mut h));
}
