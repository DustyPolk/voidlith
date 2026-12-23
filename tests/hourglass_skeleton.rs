//! Hourglass, the Tech Demo (examples/hourglass): its skeleton. Every
//! verb has a gamepad button; hazards hurt but never kill; the hourglass turns the world back
//! ten seconds; prompts show for a person and never for the Autopilot.

#[path = "../examples/hourglass/main.rs"]
#[allow(dead_code)]
mod hourglass;

use hourglass::journey::Phase;
use hourglass::player::{Hazard, MAX_HEALTH, MIN_HEALTH, VERBS, Verb};
use voidlith::prelude::*;
use voidlith::input::InputDevice;

#[test]
fn every_verb_has_a_gamepad_button() {
    let h = hourglass::headless().unwrap();
    for verb in VERBS {
        assert!(h.engine.input.bound_on_pad(verb.action()), "{verb:?} has no gamepad binding");
        assert!(h.engine.input.label_on(verb.action(), InputDevice::Keyboard).is_some(), "{verb:?} has no key");
    }
    assert_eq!(VERBS.len(), 5);
    assert!(VERBS.contains(&Verb::Hourglass));
}

#[test]
fn a_hazard_hurts_and_knocks_back_but_never_kills() {
    let mut h = hourglass::headless_at(Some("shaft"), 1, false).unwrap();
    for _ in 0..30 {
        h.step();
    }
    let hero = h.engine.game.stage.hero.id.unwrap();
    let at = h.engine.actors.get(hero).unwrap().pos;
    // Something that hurts, just right of the hero and touching it.
    h.engine.game.stage.hazards.push(Hazard {
        min: at + Vec2::new(-2.0, -20.0),
        max: at + Vec2::new(12.0, 2.0),
        damage: 2.0,
    });
    h.step();
    assert_eq!(h.engine.game.stage.hero.health, MAX_HEALTH - 2.0);
    let body = h.engine.actors.get(hero).unwrap();
    assert!(body.vel.x < -1.0 && body.vel.y < -1.0, "not knocked back up and away to the left: {:?}", body.vel);
    // Standing in hurt across the whole room for twenty seconds hurts many times and kills never.
    h.engine.game.stage.hazards[0] = Hazard {
        min: Vec2::new(0.0, 0.0),
        max: Vec2::new(640.0, 180.0),
        damage: 2.0,
    };
    let mut least = MAX_HEALTH;
    for _ in 0..1200 {
        h.step();
        least = least.min(h.engine.game.stage.hero.health);
        assert!(h.engine.actors.get(hero).is_some(), "the hero's body is gone");
    }
    let g = &h.engine.game;
    assert!(g.stage.hero.hurts >= 10, "hurt only {} times", g.stage.hero.hurts);
    assert_eq!(least, MIN_HEALTH);
    assert_eq!(g.journey.phase, Phase::Piece(1), "the shaft was left or begun again");
}

#[test]
fn holding_the_hourglass_for_ten_seconds_returns_the_world_to_ten_seconds_before() {
    let mut h = hourglass::headless_at(Some("caverns"), 1, false).unwrap();
    let mut seen = std::collections::HashMap::new();
    // Twelve seconds of play: walk, then dig into the floor and throw bombs that blast it.
    for frame in 0..720u32 {
        let input = &mut h.engine.input;
        input.set_key(Key::D, (100..160).contains(&frame) || (400..430).contains(&frame));
        input.set_key(Key::J, frame >= 200 && frame % 16 < 2);
        input.set_key(Key::K, matches!(frame, 300 | 500 | 600));
        h.step();
        seen.insert(h.engine.time.tick, hourglass::state_hash(&h));
    }
    let from = h.engine.time.tick;
    let g = &h.engine.game.stage.hero;
    assert!(g.blasts >= 2, "only {} bombs went off", g.blasts);
    for key in [Key::D, Key::J, Key::K] {
        h.engine.input.set_key(key, false);
    }
    // Hold the hourglass for ten seconds and a little more: time goes back as far as it can.
    h.engine.input.set_key(Key::R, true);
    for _ in 0..660 {
        h.step();
    }
    assert!(h.engine.time.is_rewinding());
    let at = h.engine.time.tick;
    assert!(from - at >= 600, "went back only {} ticks", from - at);
    assert_ne!(seen[&at], seen[&from], "nothing changed in those ten seconds");
    // The engine's hash marks time held going back; the world is read without that mark.
    h.engine.time.rewinding(false);
    let back = hourglass::state_hash(&h);
    h.engine.time.rewinding(true);
    assert_eq!(back, seen[&at], "the world at tick {at} is not as it was");
    // Let go, and play goes on from there.
    h.engine.input.set_key(Key::R, false);
    h.step();
    assert!(!h.engine.time.is_rewinding());
    assert_eq!(h.engine.time.tick, at + 1);
    assert_eq!(h.engine.game.journey.turns, 1);
}

#[test]
fn prompts_show_for_a_person_and_never_for_the_autopilot() {
    // The same start, with nobody pressing anything: one game a person's, one the Autopilot's.
    let mut person = hourglass::headless_at(Some("clifftop"), 1, false).unwrap();
    let mut pilot = hourglass::headless_at(Some("clifftop"), 1, true).unwrap();
    for _ in 0..60 {
        person.step();
        pilot.step();
    }
    assert_eq!(person.engine.game.prompt_on_screen().map(|p| p.0), Some(Verb::Move));
    assert_eq!(pilot.engine.game.prompt_on_screen(), None);
    // What is on screen differs only in the prompt's line, at the bottom.
    let (w, _, seen) = person.read_output();
    let (_, _, unseen) = pilot.read_output();
    let row = |y: usize, px: &[u8]| px[y * w as usize * 4..(y + 1) * w as usize * 4].to_vec();
    assert!((160..180).any(|y| row(y, &seen) != row(y, &unseen)), "no prompt drawn for the person");
    assert!((0..150).all(|y| row(y, &seen) == row(y, &unseen)), "the two games differ above the prompt");
    // Moving puts the move prompt away, and the jump prompt comes next.
    person.engine.input.set_key(Key::D, true);
    for _ in 0..40 {
        person.step();
    }
    assert_eq!(person.engine.game.prompt_on_screen().map(|p| p.0), Some(Verb::Jump));
    // In a whole Autopilot run, not one frame shows a prompt.
    let run = hourglass::autopilot::run(None, None, None).unwrap();
    assert!(run.finished);
    assert_eq!(run.prompt_frames, 0);
}

/// The most ticks the Autopilot takes over one set piece: up to 60 s of play, its
/// fade, and the opening card's seconds before the first.
const PIECE_TICKS: u64 = 60 * 70;

#[test]
fn the_hourglass_never_reaches_back_into_the_piece_before() {
    let mut h = hourglass::headless().unwrap();
    h.engine.game.autopilot = true;
    let mut pilot = hourglass::autopilot::Autopilot::default();
    while h.engine.game.journey.phase != Phase::Piece(1) || h.engine.game.journey.next.is_some() {
        pilot.drive(&mut h);
        h.step();
        assert!(h.engine.time.tick < PIECE_TICKS, "the Autopilot did not reach the shaft");
    }
    let began = h.engine.game.stage.began;
    for _ in 0..120 {
        h.step();
    }
    h.engine.input.set_key(Key::R, true);
    for _ in 0..300 {
        h.step();
        assert!(h.engine.time.tick >= began, "went back to tick {}, before the shaft began at {began}", h.engine.time.tick);
        assert_eq!(h.engine.game.journey.phase, Phase::Piece(1));
    }
    assert!(!h.engine.time.is_rewinding(), "still going back at the start of the piece");
}

#[test]
fn a_save_taken_mid_piece_loads_into_a_fresh_game_that_plays_on_the_same() {
    // Clips draw from a save of the world in a fresh engine: the game's own state must
    // go into the save and come back out of it.
    let mut h = hourglass::headless().unwrap();
    h.engine.game.autopilot = true;
    let mut pilot = hourglass::autopilot::Autopilot::default();
    while h.engine.game.journey.phase != Phase::Piece(2) || h.engine.game.stage.ticks() < 150 {
        pilot.drive(&mut h);
        h.step();
        assert!(h.engine.time.tick < 2 * PIECE_TICKS, "the Autopilot did not reach the caverns");
    }
    // A bomb in flight and dug rock, so that the hero's own state is not trivial.
    h.engine.input.set_key(Key::K, true);
    h.engine.input.set_key(Key::J, true);
    h.step();
    let save = h.engine.save_world().unwrap();
    let mut fresh = hourglass::headless().unwrap();
    fresh.engine.load_world(&save).unwrap();
    assert_eq!(hourglass::state_hash(&fresh), hourglass::state_hash(&h));
    assert_eq!(fresh.engine.game.journey.phase, Phase::Piece(2));
    assert_eq!(fresh.engine.game.journey.past_names(), ["clifftop", "shaft"]);
    for frame in 0..240 {
        for g in [&mut h, &mut fresh] {
            g.engine.input.set_key(Key::K, false);
            g.engine.input.set_key(Key::J, false);
            g.engine.input.set_key(Key::D, frame > 30);
            g.step();
        }
        assert_eq!(hourglass::state_hash(&fresh), hourglass::state_hash(&h), "the loaded game went another way at frame {frame}");
    }
}
