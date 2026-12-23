//! The pin of Foresight's film (SPEC.md section 6): the developer's half.
//!
//! Every test drives a real game through the headless runner, with its keys and with the
//! mouse on the tuning panel, as `tests/tune_panel.rs` does, and checks what a developer or a
//! tool can observe: what the panel's control says, the film's world, the live state hash,
//! the recorded input, what the game saw of its button.
//!
//! - The panel's control pins the film. The game's button is let go and a tuned value is
//!   dragged: the film starts again from a fresh copy and ends another way, while the live
//!   world, its state hash, the game and the recorded input stay as they were. The unpin
//!   gives the game the release, and the world plays out as the pinned film showed.
//! - A pinned film plays in displayed frames as a held game's plays in ticks.
//! - With the time controls off, or with no film, the control refuses and says why.
//! - Stepping, scrubbing and resuming with the time controls unpin first. An unpin puts
//!   back the pause a film was pinned in.
//! - A window that lost focus while a film was pinned is told to the game as a lost focus.
//! - The key pins and unpins, and opens the panel.
//! - A Bug Report and a clip made around a pin replay.

#![cfg(all(feature = "foresight", feature = "debug-overlay", feature = "rewind", feature = "save"))]

use voidlith::engine::foresight::{End, Pin, PinRefusal, Playback, Tuning, Waits};
use voidlith::engine::tuning::{TuneValue, WidgetRect};
use voidlith::headless::HeadlessGame;
use voidlith::input::InputFrame;
use voidlith::prelude::*;
use voidlith::save::{from_json, to_json};
use voidlith::sim::StateHash;
use serde::{Deserialize, Serialize};

const W: u32 = 128;
const H: u32 = 72;
/// The film's length in future ticks.
const TICKS: u32 = 40;
/// The blast's radius, until it is tuned.
const RADIUS: f32 = 5.0;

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

/// The action: a blast at the aim, as wide as the tuned value says.
fn blast(world: &mut World, aim: &IVec2, tuning: &Tuning) {
    let radius = match tuning.get("blast.radius") {
        Some(TuneValue::Number(radius)) => radius,
        _ => RADIUS,
    };
    if let Some(t) = world.terrain.as_mut() {
        t.explode(aim.as_vec2(), radius, 120, |_| {});
    }
}

/// The film waits two steps, plays 40 future ticks at four a step, holds its last frame for
/// 12 steps, shows the present for 6 and plays again.
fn play() -> Playback {
    let mut play = Playback::ticks(TICKS);
    (play.speed, play.rest, play.end) = (4, 2, End::Loop { hold: 12, gap: 6 });
    play
}

/// A game played by one key. Space holds the world and asks for the film of a blast at the
/// tank's floor; letting it go commits. A window that lost focus let go of it, not the
/// player: the game then backs out. It counts what it saw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Blaster {
    holding: bool,
    updates: u32,
    releases: u32,
    commits: u32,
    lost: u32,
    /// Ticks that saw the pin's key, F2, pressed or held.
    saw_pin_key: u32,
}

const AIM: IVec2 = IVec2::new(36, 40);

impl Blaster {
    fn init(ctx: &mut Ctx) -> Blaster {
        ctx.tune("blast.radius", RADIUS, 2.0..=12.0);
        ctx.world.create_terrain(W, H, Vec2::ZERO, 10).generate_materials(scene);
        Blaster { holding: false, updates: 0, releases: 0, commits: 0, lost: 0, saw_pin_key: 0 }
    }
}

impl Game for Blaster {
    fn update(&mut self, ctx: &mut Ctx) {
        let lost = ctx.input.focus_lost();
        self.updates += 1;
        self.releases += ctx.input.key_released(Key::Space) as u32;
        self.lost += lost as u32;
        self.saw_pin_key += (ctx.input.key_pressed(Key::F2) || ctx.input.key_down(Key::F2) || ctx.input.key_released(Key::F2)) as u32;
        if ctx.input.key_down(Key::Space) && !lost {
            ctx.time.pause_world(true);
            self.holding = true;
            ctx.foresee(blast, AIM, play());
        } else if self.holding {
            self.holding = false;
            if !lost {
                ctx.commit_foresight(blast, AIM);
                self.commits += 1;
            }
            ctx.time.pause_world(false);
        }
    }

    fn draw(&self, _: &mut Frame) {}

    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(Some(to_json(self)?))
    }

    fn load_state(&mut self, _: &str, bytes: &[u8]) -> Result<(), String> {
        *self = from_json(bytes)?;
        Ok(())
    }
}

type Game_ = HeadlessGame<Blaster>;

fn config() -> Config {
    let mut cfg = Config::new("foresight pin");
    cfg.save_version = "blaster-1".into();
    cfg.gfx = GfxConfig { virtual_size: (320, 180), guard: 8, max_sprites: 4096, max_particles: 1024, ..Default::default() };
    cfg
}

/// A game with no time controls: 1280 by 720, the panel closed.
fn bare() -> Game_ {
    HeadlessGame::new(&config(), 4, Blaster::init).unwrap()
}

/// A game with the time controls on and its input recorded.
fn game() -> Game_ {
    let mut h = bare();
    h.engine.enable_time_controls(600);
    h.engine.record_input(3600);
    h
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
fn film(h: &Game_) -> Option<(u32, bool, u64)> {
    h.engine.foresight_film().map(|v| (v.tick, v.shown, world_hash(v.world)))
}

fn run(h: &mut Game_, frames: u32) {
    for _ in 0..frames {
        h.step();
    }
}

/// The sand falls for 20 frames, then Space is held for `held` frames.
fn hold(h: &mut Game_, held: u32) {
    run(h, 20);
    h.engine.input.set_key(Key::Space, true);
    run(h, held);
    assert!(h.engine.game.holding && film(h).is_some(), "a film is asked for");
}

/// Steps until the film shows its last frame, and gives that frame's world.
fn last_frame(h: &mut Game_) -> u64 {
    for _ in 0..80 {
        h.step();
        if let Some((TICKS, true, world)) = film(h) {
            return world;
        }
    }
    panic!("no film reached its end: {:?}", film(h).map(|f| (f.0, f.1)));
}

fn rect(h: &Game_, key: &str) -> WidgetRect {
    h.engine.tune_widget_rect(key).unwrap_or_else(|| panic!("the panel drew no {key}"))
}

fn mouse(h: &mut Game_, at: Vec2, down: bool) {
    h.engine.input.mouse_window = at;
    h.engine.input.set_mouse_button(MouseButton::Left, down);
    h.step();
}

fn click(h: &mut Game_, at: Vec2) {
    mouse(h, at, true);
    mouse(h, at, false);
}

/// A click on the panel's pin control.
fn click_pin(h: &mut Game_) {
    let control = rect(h, "foresight.pin");
    click(h, control.centre());
}

fn tap(h: &mut Game_, key: Key) {
    h.engine.input.set_key(key, true);
    h.step();
    h.engine.input.set_key(key, false);
    h.step();
}

/// Drags the bar of the blast's radius `by` pixels, with the mouse.
fn drag_radius(h: &mut Game_, by: f32) -> f32 {
    if h.engine.tune_widget_rect("blast.radius").is_none() {
        let heading = rect(h, "blast.");
        click(h, heading.centre());
    }
    let bar = rect(h, "blast.radius");
    mouse(h, bar.centre(), true);
    mouse(h, bar.centre() + Vec2::new(by, 0.0), true);
    mouse(h, bar.centre() + Vec2::new(by, 0.0), false);
    radius(h)
}

fn radius(h: &Game_) -> f32 {
    match h.engine.tuning.get("blast.radius") {
        Some(TuneValue::Number(radius)) => radius,
        other => panic!("{other:?}"),
    }
}

/// Everything recorded of the input so far.
fn recorded(h: &Game_) -> Vec<InputFrame> {
    let log = h.engine.input_log().unwrap();
    (log.start_tick()..log.end_tick()).map(|t| *log.get(t).unwrap()).collect()
}

/// What must not change while a film is pinned: the live state, the live world, the game,
/// the ticks, and the recorded input.
fn live(h: &Game_) -> (u64, u64, Blaster, u64, Vec<InputFrame>) {
    (h.engine.state_hash(), world_hash(&h.engine.world), h.engine.game.clone(), h.engine.time.tick, recorded(h))
}

/// A held game whose film the panel's control has pinned.
fn pinned() -> Game_ {
    let mut h = game();
    h.engine.set_tune_panel(true);
    hold(&mut h, 12);
    click_pin(&mut h);
    assert_eq!(h.engine.foresight_pin(), Pin::Pinned(Waits::Nothing), "the control pinned the film");
    h
}

#[test]
fn a_pinned_film_starts_again_with_a_dragged_value_and_the_live_game_stays_as_it_was() {
    let mut h = pinned();
    let first = last_frame(&mut h);
    let before = live(&h);

    // The developer lets go of the game's button to use the mouse.
    let rows = rect(&h, "blast.");
    h.engine.input.set_key(Key::Space, false);
    run(&mut h, 5);
    assert_eq!(h.engine.foresight_pin(), Pin::Pinned(Waits::Release), "the panel says a release waits for the unpin");
    assert!(h.engine.tune_widget_rect("foresight.note").is_some_and(|note| note.size.y > 0.0), "under the control");
    assert_eq!(rect(&h, "blast."), rows, "and the rows under it stay where the mouse is going");

    let dragged = drag_radius(&mut h, 40.0);
    assert!(dragged > RADIUS + 2.0, "the bar moved the tuned value: {dragged}");
    let second = last_frame(&mut h);
    assert_ne!(second, first, "the film ends another way with the dragged value");

    // A fresh copy: the film is the one a game shows whose value was that from the start.
    let mut twin = game();
    twin.engine.tuning.set("blast.radius", TuneValue::Number(dragged)).unwrap();
    hold(&mut twin, 12);
    assert_eq!(second, last_frame(&mut twin), "the film started again from the frozen world, not from the first film's");

    assert_eq!(live(&h), before, "the live state, world, game, ticks and recorded input are as they were");

    // The unpin: the game's next tick sees the button let go, and commits.
    click_pin(&mut h);
    assert_eq!(h.engine.foresight_pin(), Pin::Refused(PinRefusal::NoFilm), "unpinned, and the commit ended the film");
    let game = &h.engine.game;
    assert_eq!((game.releases, game.commits, game.lost, game.updates), (1, 1, 0, before.2.updates + 1), "one tick ran, and saw one release");
    let from = h.engine.time.world_ticks();
    while h.engine.time.world_ticks() < from + TICKS as u64 {
        h.step();
    }
    assert_eq!(world_hash(&h.engine.world), second, "the world plays out as the pinned film showed");
}

#[test]
fn a_pinned_film_plays_in_displayed_frames_as_a_held_games_plays_in_ticks() {
    let mut held = game();
    hold(&mut held, 12);
    let mut h = pinned();
    // The click took two frames: a tick ran in the first, which pinned, and none in the second.
    run(&mut held, 2);
    let tick = h.engine.time.tick;
    assert_eq!(held.engine.time.tick, tick + 1);
    let mut shown = [0, 0];
    for frame in 0..90 {
        h.step();
        held.step();
        assert_eq!(film(&h), film(&held), "frame {frame} of the pin");
        shown[film(&h).is_some_and(|(_, shown, _)| shown) as usize] += 1;
    }
    assert!(shown[0] > 10 && shown[1] > 50, "the film was shown, gave way to the present and played again: {shown:?}");
    assert_eq!(h.engine.time.tick, tick, "no tick ran in the 90 frames");
    assert_eq!(held.engine.time.tick, tick + 91);
}

#[test]
fn with_the_time_controls_off_the_pin_refuses_and_says_why() {
    let mut h = bare();
    h.engine.set_tune_panel(true);
    h.step();
    assert!(h.engine.tune_widget_rect("foresight.pin").is_none(), "a game that never asked for a film has no such row");
    hold(&mut h, 12);
    let refused = Pin::Refused(PinRefusal::TimeControlsOff);
    assert_eq!(h.engine.foresight_pin(), refused);
    assert!(PinRefusal::TimeControlsOff.why().contains("Config::time_controls"), "it names what to turn on");
    let tick = h.engine.time.tick;
    click_pin(&mut h);
    assert_eq!((h.engine.foresight_pin(), h.engine.time.tick), (refused, tick + 2), "the click pinned nothing, and the game went on");
    assert_eq!(h.engine.pin_foresight(), Err(PinRefusal::TimeControlsOff));
    assert!(h.engine.tune_widget_rect("foresight.note").is_some_and(|note| note.size.y > 0.0), "the panel says why, under the control");
}

#[test]
fn with_no_film_the_pin_refuses_and_says_why() {
    let mut h = game();
    h.engine.set_tune_panel(true);
    hold(&mut h, 12);
    h.engine.input.set_key(Key::Space, false);
    run(&mut h, 3);
    assert_eq!(h.engine.game.commits, 1);
    let refused = Pin::Refused(PinRefusal::NoFilm);
    assert_eq!(h.engine.foresight_pin(), refused);
    let tick = h.engine.time.tick;
    click_pin(&mut h);
    assert_eq!((h.engine.foresight_pin(), h.engine.time.tick), (refused, tick + 2), "the click pinned nothing, and the game went on");
    assert_eq!(h.engine.pin_foresight(), Err(PinRefusal::NoFilm));
}

#[test]
fn stepping_with_the_time_controls_unpins_first_and_the_tick_sees_the_release() {
    for by_key in [true, false] {
        let mut h = pinned();
        h.engine.input.set_key(Key::Space, false);
        run(&mut h, 3);
        let tick = h.engine.time.tick;
        if by_key {
            tap(&mut h, Key::F6);
        } else {
            h.engine.step_tick();
            assert_ne!(h.engine.foresight_pin(), Pin::Pinned(Waits::Release), "unpinned before the tick runs");
            run(&mut h, 2);
        }
        assert!(h.engine.timeline.controls.paused, "the pause stays");
        assert!(!matches!(h.engine.foresight_pin(), Pin::Pinned(_)), "by key: {by_key}");
        let game = &h.engine.game;
        assert_eq!((h.engine.time.tick, game.releases, game.commits), (tick + 1, 1, 1), "one tick, which saw the release (by key: {by_key})");
    }
}

#[test]
fn resuming_with_the_time_controls_unpins_first() {
    for by_key in [true, false] {
        let mut h = pinned();
        let tick = h.engine.time.tick;
        if by_key {
            tap(&mut h, Key::F5);
        } else {
            h.engine.resume();
            run(&mut h, 2);
        }
        assert!(!h.engine.timeline.controls.paused);
        assert_eq!((h.engine.foresight_pin(), h.engine.time.tick), (Pin::Ready, tick + 2), "the game goes on, its film unpinned (by key: {by_key})");
        // A pause that begins later is a pause, not the pin again.
        h.engine.pause();
        assert_eq!(h.engine.foresight_pin(), Pin::Ready);
        let at = film(&h);
        run(&mut h, 5);
        assert_eq!(film(&h), at, "and its film stands still, as in any pause");
    }
}

/// A film pinned in a pause of the time controls goes back to that pause at the unpin.
#[test]
fn unpinning_puts_back_the_pause_the_film_was_pinned_in() {
    for by_key in [true, false] {
        let mut h = game();
        hold(&mut h, 12);
        h.engine.pause();
        run(&mut h, 2);
        let tick = h.engine.time.tick;
        if by_key {
            tap(&mut h, Key::F2);
        } else {
            h.engine.pin_foresight().unwrap();
        }
        assert_eq!(h.engine.foresight_pin(), Pin::Pinned(Waits::Nothing));
        if by_key {
            tap(&mut h, Key::F2);
        } else {
            h.engine.unpin_foresight();
            run(&mut h, 2);
        }
        run(&mut h, 3);
        assert!(h.engine.timeline.controls.paused, "the game is paused as before the pin (by key: {by_key})");
        assert_eq!((h.engine.foresight_pin(), h.engine.time.tick), (Pin::Ready, tick), "no tick ran, and the film is no longer pinned");
    }
}

#[test]
fn scrubbing_with_the_time_controls_unpins_first() {
    for by_key in [true, false] {
        let mut h = pinned();
        let tick = h.engine.time.tick;
        if by_key {
            tap(&mut h, Key::F9);
        } else {
            assert_eq!(h.engine.scrub_by(-2), Ok(tick - 2));
            h.step();
        }
        assert!(h.engine.time.tick < tick && h.engine.timeline.controls.paused, "paused at an earlier tick");
        assert_eq!(h.engine.foresight_pin(), Pin::Refused(PinRefusal::NoFilm), "the film of the moment scrubbed away from is no film to pin (by key: {by_key})");
        let at = h.engine.time.tick;
        run(&mut h, 20);
        assert_eq!((h.engine.time.tick, film(&h)), (at, None), "nothing plays on");
    }
}

#[test]
fn a_window_that_lost_focus_while_a_film_was_pinned_is_told_to_the_game_as_a_lost_focus() {
    let mut h = pinned();
    let before = live(&h);
    // Alt-tab: the window loop lets go of every key.
    h.engine.input.lose_focus();
    run(&mut h, 30);
    assert_eq!(h.engine.foresight_pin(), Pin::Pinned(Waits::FocusLost), "the panel says so");
    assert_eq!(live(&h), before, "the film stays pinned and the game saw nothing");
    assert!(film(&h).is_some());
    h.engine.unpin_foresight();
    h.step();
    let game = &h.engine.game;
    assert_eq!((game.lost, game.commits, game.holding, game.updates), (1, 0, false, before.2.updates + 1), "the game was told of the lost focus in its next tick, and backed out");
    assert_eq!(world_hash(&h.engine.world), before.1, "nothing was blasted");
}

#[test]
fn the_key_pins_and_unpins_and_opens_the_panel() {
    let mut h = game();
    run(&mut h, 5);
    tap(&mut h, Key::F2);
    assert!(!h.engine.tune_panel_open() && h.engine.time.tick == 7, "in a game that asked for no film yet the key does nothing");
    assert!(h.engine.game.saw_pin_key > 0, "and reaches the game");
    let saw = h.engine.game.saw_pin_key;
    hold(&mut h, 12);
    let tick = h.engine.time.tick;
    tap(&mut h, Key::F2);
    assert_eq!(h.engine.foresight_pin(), Pin::Pinned(Waits::Nothing));
    assert!(h.engine.tune_panel_open() && h.engine.tune_widget_rect("foresight.pin").is_some(), "the pin opened the panel, where its control is");
    assert_eq!(h.engine.time.tick, tick, "no tick ran from the press on");
    tap(&mut h, Key::F2);
    assert_eq!((h.engine.foresight_pin(), h.engine.time.tick), (Pin::Ready, tick + 2), "the key unpinned it, and the game went on");
    run(&mut h, 3);
    assert_eq!(h.engine.game.saw_pin_key, saw, "the game saw nothing of the key that pinned and unpinned");
    h.engine.set_foresight_pin_key(None);
    tap(&mut h, Key::F2);
    assert_eq!(h.engine.foresight_pin(), Pin::Ready, "no key, no pin");
}

/// The keys of a session's frame: held from frame 130 to `release`.
fn session(h: &mut Game_, frame: u64, release: u64) {
    h.engine.input.set_key(Key::Space, (130..release).contains(&frame));
    h.step();
}

/// A film pinned at `at` for 40 displayed frames, with a tuned value dragged and put back.
fn pin_for_a_while(h: &mut Game_) {
    h.engine.pin_foresight().unwrap();
    h.engine.set_tune_panel(true);
    run(h, 10);
    let dragged = drag_radius(h, 40.0);
    run(h, 20);
    assert!(dragged > RADIUS + 2.0 && film(h).is_some());
    h.engine.tuning.set("blast.radius", TuneValue::Number(RADIUS)).unwrap();
    run(h, 10);
    h.engine.set_tune_panel(false);
    h.engine.unpin_foresight();
}

#[cfg(feature = "bugs")]
#[test]
fn a_bug_report_made_after_a_pin_replays_to_the_same_state() {
    let mut h = game();
    h.engine.keep_bugs(4);
    for frame in 0..200 {
        session(&mut h, frame, 300);
    }
    pin_for_a_while(&mut h);
    for frame in 200..420 {
        session(&mut h, frame, 300);
    }
    assert_eq!((h.engine.time.tick, h.engine.game.commits), (420, 1), "the frames of the pin were no ticks");
    let report = h.engine.capture_bug_report().unwrap();
    let mut replay = bare();
    assert_eq!(replay.engine.replay_bug_report(&report).unwrap(), 420);
    assert_eq!(replay.engine.state_hash(), h.engine.state_hash(), "the replay reaches the state the report was made in");
    assert_eq!(replay.engine.game, h.engine.game);
    for frame in 420..480 {
        session(&mut h, frame, 300);
        session(&mut replay, frame, 300);
        assert_eq!(replay.engine.state_hash(), h.engine.state_hash(), "frame {frame} after the report");
    }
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

/// The clip's 120 frames are every second tick from 322 on. The hold lasts from 130 to 400
/// and the film was pinned at 200, so the clip begins in the hold and shows the commit. A
/// film that was pinned may be at another frame in the clip than it was on screen (SPEC 6):
/// the frames compared are those of the world moving again.
#[cfg(feature = "clips")]
#[test]
fn a_clip_made_after_a_pin_shows_the_live_pictures_of_the_world_that_followed() {
    let mut h = game();
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("foresight_pin_clip");
    let _ = std::fs::remove_dir_all(&dir);
    h.engine.clips.dir = dir;
    h.engine.keep_clips(4);
    let (end, release, first) = (560u64, 400, 560 - 238);
    let mut live = Vec::new();
    for frame in 0..end {
        if frame == 200 {
            pin_for_a_while(&mut h);
        }
        session(&mut h, frame, release);
        let at = h.engine.time.played();
        if at >= first && (at - first).is_multiple_of(2) {
            live.push((at, h.engine.renderer.read_final().2));
        }
    }
    assert_eq!((live.len(), h.engine.game.commits), (120, 1));
    h.engine.save_clip(4.0).unwrap();
    let clip = h.engine.wait_for_clip().unwrap().unwrap();
    assert_eq!(clip.frames, 120);
    let mut compared = 0;
    for (index, (at, picture)) in live.iter().enumerate().filter(|(_, (at, _))| *at > release + 1) {
        let drawn = read_png(&clip.folder.join(format!("{index:04}.png")));
        let differ = picture.chunks_exact(4).zip(drawn.chunks_exact(4)).filter(|(a, b)| a != b).count();
        assert_eq!(differ, 0, "frame {index} of the clip (tick {at}) is not the picture the game showed: {differ} pixels differ");
        compared += 1;
    }
    assert!(compared > 70, "{compared} frames after the commit");
}
