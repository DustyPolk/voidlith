//! Hourglass set pieces 1 and 5: the Clifftop in a night storm, and
//! Dawn on the same clifftop. Each is started directly and played by the Autopilot.

#[path = "../examples/hourglass/main.rs"]
#[allow(dead_code)]
mod hourglass;

use hourglass::autopilot::Autopilot;
use hourglass::journey::{Phase, piece_named};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::weather::WeatherEvent;

/// What one piece's play under the Autopilot did, frame by frame.
#[derive(Default)]
struct Played {
    frames: u32,
    /// The moments photographed, by name as their pictures have it: `<phase>_<moment>`.
    moments: Vec<String>,
    /// Where ground strikes landed.
    strikes: Vec<Vec2>,
    /// The most pixels of the terrain burning at once.
    most_burning: usize,
    /// The hero's lowest feet.
    lowest: f32,
}

/// Plays the piece the game is in to its end under the Autopilot, at most `frames` frames.
fn play_piece(h: &mut HeadlessGame<hourglass::Hourglass>, frames: u32, mut each: impl FnMut(&HeadlessGame<hourglass::Hourglass>)) -> Played {
    let piece = h.engine.game.journey.phase;
    let mut pilot = Autopilot::default();
    let mut played = Played::default();
    while h.engine.game.journey.phase == piece && played.frames < frames {
        pilot.drive(h);
        h.step();
        played.frames += 1;
        played.moments.extend(h.engine.game.stage.moments.iter().map(|m| format!("{}_{}", m.0, m.1)));
        for e in h.engine.weather.events() {
            if let WeatherEvent::Lightning { pos, ground: true } = *e {
                played.strikes.push(pos);
            }
        }
        if played.frames % 10 == 0 {
            played.most_burning = played.most_burning.max(count(h, &[Material::Fire, Material::BurningGrass]));
        }
        played.lowest = played.lowest.max(h.engine.game.stage.hero.at.y);
        each(h);
    }
    played
}

/// Pixels of the terrain made of one of `what`.
fn count(h: &HeadlessGame<hourglass::Hourglass>, what: &[Material]) -> usize {
    let Some(t) = h.engine.world.terrain.as_ref() else { return 0 };
    let (w, ht) = t.size();
    (0..w as i32).flat_map(|x| (0..ht as i32).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y).is_some_and(|m| what.contains(&m))).count()
}

#[test]
fn the_autopilot_plays_the_clifftop_lightning_splits_the_tree_the_grass_burns_and_the_ground_gives_way() {
    let mut h = hourglass::headless_at(Some("clifftop"), 1, true).unwrap();
    let mut crust_fragments = 0u32;
    let played = play_piece(&mut h, 60 * 75, |h| {
        crust_fragments += h
            .engine
            .world
            .solids
            .iter()
            .filter(|(_, s)| s.fragment && (460..=508).contains(&s.pos.x) && s.pos.y >= 224)
            .count() as u32;
    });
    assert_eq!(h.engine.game.journey.phase, Phase::Piece(piece_named("shaft").unwrap()), "the Clifftop did not end in {} frames", played.frames);
    let seconds = played.frames as f32 / 60.0;
    assert!((45.0..=60.0).contains(&seconds), "the Clifftop took {seconds:.1} s");
    for moment in ["title_card", "clifftop_lightning", "clifftop_tree_burning", "clifftop_collapse"] {
        assert!(played.moments.iter().any(|m| m == moment), "no {moment} moment: {:?}", played.moments);
    }
    // The map stands the dead tree at x 576, on ground at y 232; the shaft's mouth is at
    // x 448 to 512, in ground at y 216.
    assert!(played.strikes.iter().any(|s| (556.0..616.0).contains(&s.x) && s.y < 224.0), "no strike landed on the tree: {:?}", played.strikes);
    assert!(played.most_burning > 150, "only {} pixels burned at once: the grass did not catch", played.most_burning);
    assert!(played.lowest > 290.0, "the hero never dropped into the shaft (lowest feet {})", played.lowest);
    assert!(crust_fragments > 0, "the crust over the hollow never fell as a Fragment");
}

#[test]
fn the_autopilot_plays_dawn_snow_settles_the_clouds_break_and_the_end_card_comes_up_over_the_sunrise() {
    let mut h = hourglass::headless_at(Some("dawn"), 1, true).unwrap();
    let mut most_snow = 0;
    let played = play_piece(&mut h, 60 * 75, |h| {
        if h.engine.time.tick % 30 == 0 {
            most_snow = most_snow.max(count(h, &[Material::Snow]));
        }
    });
    let journey = &h.engine.game.journey;
    assert_eq!(journey.phase, Phase::End, "Dawn did not end in {} frames", played.frames);
    assert!(journey.piece.is_some(), "the end card is not over Dawn's final shot");
    let seconds = played.frames as f32 / 60.0;
    assert!((45.0..=60.0).contains(&seconds), "Dawn took {seconds:.1} s");
    for moment in ["dawn_snow", "dawn_godrays"] {
        assert!(played.moments.iter().any(|m| m == moment), "no {moment} moment: {:?}", played.moments);
    }
    assert!(most_snow > 400, "only {most_snow} pixels of snow settled");
    assert!(h.engine.weather.readings().cover < 0.4, "the clouds did not break: cover {}", h.engine.weather.readings().cover);
    // The hero climbed out of the shaft onto the clifftop (its ground is at y 200 to 232).
    assert!(h.engine.game.stage.hero.at.y <= 240.0, "the hero is still in the shaft at {:?}", h.engine.game.stage.hero.at);
}

#[test]
fn the_bolt_that_splits_the_tree_throws_the_hero_back_without_hurting_or_flashing_it() {
    let mut h = hourglass::headless_at(Some("clifftop"), 1, true).unwrap();
    let mut pilot = Autopilot::default();
    let mut at_strike = None;
    let mut furthest_back = f32::MAX;
    for _ in 0..60 * 40 {
        pilot.drive(&mut h);
        h.step();
        let stage = &h.engine.game.stage;
        let hero = h.engine.actors.get(stage.hero.id.unwrap()).unwrap();
        if stage.moments.contains(&("clifftop", "lightning")) {
            // The picture of the strike: the hero in it is not a white flash.
            assert_eq!(hero.flash, 0.0, "the hero flashes in the picture of the strike");
            at_strike = Some((h.engine.time.tick, hero.pos.x));
        }
        if let Some((tick, _)) = at_strike {
            furthest_back = furthest_back.min(hero.pos.x);
            if h.engine.time.tick > tick + 30 {
                break;
            }
        }
    }
    let (_, x) = at_strike.expect("the tree was never struck");
    assert_eq!(h.engine.game.stage.hero.hurts, 0, "the bolt hurt the hero");
    assert!(furthest_back < x - 4.0, "the bolt did not throw the hero back: from x {x} to no further than {furthest_back}");
}

/// What stands in the dead tree's box, above the ground, where the map stands it: the
/// tree, burning or not, as the Clifftop has it, or charred, as Dawn has it. Snow and gases
/// are left out.
fn tree_standing(h: &HeadlessGame<hourglass::Hourglass>) -> Vec<(i32, i32)> {
    let t = h.engine.world.terrain.as_ref().unwrap();
    let standing = |m: Material| ![Material::Snow, Material::Smoke, Material::Steam].contains(&m);
    (556..620).flat_map(|x| (180..230).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y).is_some_and(standing)).collect()
}

#[test]
fn dawn_after_the_clifftop_shows_the_tree_the_clifftop_burnt() {
    let mut h = hourglass::headless_at(Some("clifftop"), 1, true).unwrap();
    let mut pilot = Autopilot::default();
    let dawn = Phase::Piece(piece_named("dawn").unwrap());
    let mut left = Vec::new();
    while h.engine.game.journey.phase != dawn {
        if h.engine.game.journey.phase == Phase::Piece(0) {
            left = tree_standing(&h);
        }
        pilot.drive(&mut h);
        h.step();
        assert!(h.engine.time.tick < 60 * 60 * 6, "the journey did not reach Dawn");
    }
    let at_dawn = tree_standing(&h);
    assert!(left.len() > 40, "the Clifftop left only {} pixels of the tree", left.len());
    // The last tick of the Clifftop may burn a pixel or two more before it is left.
    let kept = at_dawn.iter().filter(|p| left.contains(p)).count();
    assert!(kept + 4 >= left.len() && at_dawn.len() <= left.len() + 4, "Dawn's tree has {} pixels, {kept} of the {} the Clifftop left", at_dawn.len(), left.len());
}

/// Plays `piece` under the Autopilot for `ticks`, saves the world, loads it into a fresh game
/// begun in the same piece, and checks that both play on the same.
fn save_and_load(piece: &str, ticks: u32) {
    let mut h = hourglass::headless_at(Some(piece), 1, true).unwrap();
    let mut pilot = Autopilot::default();
    for _ in 0..ticks {
        pilot.drive(&mut h);
        h.step();
    }
    let save = h.engine.save_world().unwrap();
    let mut fresh = hourglass::headless_at(Some(piece), 1, true).unwrap();
    fresh.engine.load_world(&save).unwrap();
    assert_eq!(hourglass::state_hash(&fresh), hourglass::state_hash(&h), "{piece}: the loaded game is not the saved one");
    for frame in 0..240 {
        for g in [&mut h, &mut fresh] {
            g.engine.input.set_key(Key::D, frame > 30);
            g.step();
        }
        assert_eq!(hourglass::state_hash(&fresh), hourglass::state_hash(&h), "{piece}: the loaded game went another way at frame {frame}");
    }
}

#[test]
fn a_save_taken_while_the_clifftop_burns_loads_and_plays_on_the_same() {
    // Twenty seconds in, the tree has been struck and the fire runs.
    save_and_load("clifftop", 60 * 20);
}

#[test]
fn a_save_taken_while_the_snow_falls_at_dawn_loads_and_plays_on_the_same() {
    save_and_load("dawn", 60 * 8);
}
