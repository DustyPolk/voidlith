//! Hourglass, the Tech Demo (examples/hourglass), whole: the Autopilot
//! plays from the opening title through all five set pieces to the end title, about four
//! minutes; every piece's moments are photographed; the recorded input replays to the same
//! state hash at every frame; and, in a release build, every piece's frames fit in a
//! sixtieth of a second, the frame that sets the piece up included.

#[path = "../examples/hourglass/main.rs"]
#[allow(dead_code)]
mod hourglass;

use hourglass::autopilot::Run;
use hourglass::journey::{PIECES, Phase};
use std::sync::OnceLock;

const DIR: &str = "target/hourglass/full";

/// The one full run every test here reads.
fn run() -> &'static Run {
    static RUN: OnceLock<Run> = OnceLock::new();
    RUN.get_or_init(|| hourglass::autopilot::run(None, Some(DIR), None).unwrap())
}

/// Seconds of play at 60 frames a second.
fn seconds(frames: u32) -> f32 {
    frames as f32 / 60.0
}

#[test]
fn the_autopilot_plays_from_the_opening_title_through_every_piece_to_the_end_title() {
    let run = run();
    assert!(run.finished, "the Autopilot did not reach the end title; it played {:?}", run.pieces);
    assert_eq!(run.pieces, PIECES.iter().map(|p| p.name).collect::<Vec<_>>());
    // A picture of each title card, of each piece as it arrives, and of each piece's moments.
    let mut want = vec!["title_card".to_string()];
    for p in PIECES {
        want.push(format!("{}_arrive", p.name));
        want.extend((p.moments)().iter().map(|m| format!("{}_{m}", p.name)));
    }
    want.push("end_card".to_string());
    for name in &want {
        let picture = run
            .pictures
            .iter()
            .find(|p| p.ends_with(&format!("_{name}.png")))
            .unwrap_or_else(|| panic!("no picture of {name}: {:?}", run.pictures));
        assert!(std::path::Path::new(DIR).join(picture).exists(), "{picture} was not saved");
    }
    assert!(std::path::Path::new(DIR).join("hourglass_frame_times.txt").exists());
}

#[test]
fn the_run_takes_about_four_minutes_and_each_piece_most_of_a_minute() {
    let run = run();
    let total = seconds(run.times.phases.iter().map(|p| p.frames).sum());
    assert!((210.0..=270.0).contains(&total), "the run takes {total:.0} s, not about four minutes");
    for p in run.times.phases.iter().filter(|p| p.name != "end") {
        let s = seconds(p.frames);
        assert!((45.0..=60.0).contains(&s), "{} takes {s:.1} s; a piece takes 45 to 60", p.name);
    }
}

#[test]
fn the_recorded_input_replays_to_the_same_state_at_every_frame() {
    let run = run();
    let replayed = hourglass::autopilot::replay(None, run.input.clone()).unwrap();
    assert_eq!(replayed.len(), run.hashes.len());
    if let Some(at) = replayed.iter().zip(&run.hashes).position(|(a, b)| a != b) {
        panic!("the replay went another way at frame {at}");
    }
}

#[test]
fn every_piece_holds_sixty_frames_a_second_its_setup_frame_included() {
    let run = run();
    // Each phase has its first frame, the one that sets it up behind the fade, apart.
    for p in &run.times.phases {
        assert!(p.setup_ms > 0.0 && p.frames > 1, "{} has no setup frame apart: {p:?}", p.name);
    }
    // Frame budgets hold only in a release build.
    if cfg!(debug_assertions) {
        return;
    }
    for p in &run.times.phases {
        assert!(p.holds_60(), "{}", run.times.report());
    }
}

#[test]
fn a_clip_taken_in_the_forge_by_a_game_begun_before_it_is_saved_as_a_gif() {
    // A clip is drawn by a fresh game on a worker thread, from a save of the world. The Forge
    // keeps a tile map loaded, and a save loads only into a game with the same maps: the
    // fresh game must begin in the Forge, not where this one began, and draw its tiles.
    // The timed run comes first: a second game playing beside it on another test thread
    // would take its CPU and break its frame budgets.
    run();
    let mut h = hourglass::headless_at(Some("caverns"), 1, true).unwrap();
    // A sprite made before the Forge's map, as the run's earlier pieces make theirs: the
    // map's tiles get other sprite ids here than in the clip's game.
    h.engine.renderer.sprite_from_rgba(1, 1, &[0, 0, 0, 255], (0, 0));
    h.engine.keep_clips(6);
    h.engine.clips.dir = "target/hourglass/clip_test".into();
    let mut pilot = hourglass::autopilot::Autopilot::default();
    let forge = PIECES.iter().position(|p| p.name == "forge").unwrap();
    while h.engine.game.journey.phase != Phase::Piece(forge) || h.engine.game.stage.ticks() < 900 {
        pilot.drive(&mut h);
        h.step();
        assert!(h.engine.time.tick < 60 * 120, "the Autopilot did not reach the Forge");
    }
    h.engine.clips.options.keep_frames = true;
    let (_, _, live) = h.engine.renderer.read_final();
    let clip = hourglass::save_clip(&mut h, 2.0).unwrap();
    let gif = clip.gif.unwrap();
    assert!(gif.exists(), "{} was not written", gif.display());
    assert_eq!(clip.frames, 60);
    // Its last frame is the moment shown: the same world, the same tiles. Sparks and smoke,
    // drawn again, may differ a little.
    let (_, _, last) = voidlith::assets::decode_png(&clip.folder.join("0059.png")).unwrap();
    let differ = live.chunks(4).zip(last.chunks(4)).filter(|(a, b)| a != b).count();
    assert!(differ * 20 < live.len() / 4, "{differ} of {} pixels of the clip's last frame differ from the game's", live.len() / 4);
}
