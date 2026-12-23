//! Hourglass, set piece 3: the Drowned Caverns. Started directly, the
//! Autopilot breaks the rock dam and leaves the cave; the flood drowns the fungus, so the
//! light near it falls; the spores ride the flood; each striking moment is photographed; a
//! save taken mid-flood loads into a fresh game and plays on the same; and the Autopilot
//! finishes the piece whatever tick it begins at.
//!
//! The Autopilot plays the piece once (`observed`) and most tests check one thing it saw.

#[path = "../examples/hourglass/main.rs"]
#[allow(dead_code)]
mod hourglass;

use hourglass::caverns::{Caverns, K_SPORE};
use hourglass::journey::{Phase, piece_named};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use std::sync::OnceLock;

type Game = HeadlessGame<hourglass::Hourglass>;

/// The longest the piece may take under the Autopilot: a minute and a half.
const LONGEST: u32 = 60 * 90;
/// How often the run reads the particles back from the graphics card.
const LOOK_EVERY: u32 = 10;

fn caverns() -> usize {
    piece_named("caverns").unwrap()
}

fn piece(h: &Game) -> Option<&Caverns> {
    h.engine.game.journey.piece.as_ref().and_then(|p| p.as_any().downcast_ref::<Caverns>())
}

/// What the Autopilot's run of the caverns showed.
struct Observed {
    /// Frames played until the journey left the caverns, if it did.
    left_after: Option<u32>,
    /// The dam's middle stood at first, and was open after.
    dam_stood: bool,
    dam_opened: bool,
    /// At least one Fragment fell from the dam once it broke.
    saw_fragment: bool,
    /// The moments named, in order.
    moments: Vec<&'static str>,
    /// For each fungus the flood drowned: where it stands, and the light the game reads just
    /// above it before the dam broke and once the flood had settled.
    drowned_light: Vec<(Vec2, f32, f32)>,
    /// The mean sideways speed of the spores over the flood's path, before the dam broke and
    /// while the flood ran, with how many spores each mean is of.
    spores_before: (f32, usize),
    spores_flood: (f32, usize),
}

fn observed() -> &'static Observed {
    static RUN: OnceLock<Observed> = OnceLock::new();
    RUN.get_or_init(play)
}

fn play() -> Observed {
    let mut h = hourglass::headless_at(Some("caverns"), 1, true).unwrap();
    let c = piece(&h).unwrap();
    let spots = *c.spots();
    let (dam_min, dam_max) = (Vec2::from(spots.dam_min), Vec2::from(spots.dam_max));
    let dam = (dam_min + dam_max) * 0.5;
    let solid = |h: &Game, at: Vec2| h.engine.world.terrain.as_ref().is_some_and(|t| t.solid(at));
    // Just above each fungus, where its light falls.
    let above = |at: Vec2| at - Vec2::new(0.0, 8.0);
    let mut seen = Observed {
        left_after: None,
        dam_stood: solid(&h, dam),
        dam_opened: false,
        saw_fragment: false,
        moments: Vec::new(),
        drowned_light: Vec::new(),
        spores_before: (0.0, 0),
        spores_flood: (0.0, 0),
    };
    let mut light_before: Vec<(Vec2, f32)> = Vec::new();
    let (mut before, mut flood) = ((0.0f32, 0usize), (0.0f32, 0usize));
    // The flood's path: from the basin's left ledge to the dam.
    let path = (dam_min.x - 330.0, dam_max.x);
    let mut pilot = hourglass::autopilot::Autopilot::default();
    for frame in 0..LONGEST {
        pilot.drive(&mut h);
        h.step();
        seen.moments.extend(h.engine.game.stage.moments.iter().map(|m| m.1));
        if h.engine.game.journey.phase != Phase::Piece(caverns()) {
            seen.left_after = Some(frame + 1);
            break;
        }
        let Some(c) = piece(&h) else { break };
        if frame == 5 {
            light_before = c.fungus().map(|(at, _)| (at, h.engine.light_at(above(at)).luma())).collect();
        }
        let (broken, settled) = (c.broken(), c.settled().is_some());
        seen.dam_opened |= broken && !solid(&h, dam);
        seen.saw_fragment |= broken && h.engine.world.solids.iter().any(|(_, s)| s.fragment);
        if settled && seen.drowned_light.is_empty() {
            let drowned: Vec<Vec2> = c.fungus().filter(|f| f.1).map(|f| f.0).collect();
            seen.drowned_light = light_before.iter().filter(|(at, _)| drowned.contains(at)).map(|&(at, was)| (at, was, h.engine.light_at(above(at)).luma())).collect();
        }
        if frame % LOOK_EVERY == 0 && !settled {
            let into = if broken { &mut flood } else { &mut before };
            for p in h.engine.renderer.read_particles().iter().filter(|p| p.kind == K_SPORE && p.pos.x > path.0 && p.pos.x < path.1) {
                into.0 += p.vel.x;
                into.1 += 1;
            }
        }
    }
    let mean = |(sum, n): (f32, usize)| (sum / n.max(1) as f32, n);
    (seen.spores_before, seen.spores_flood) = (mean(before), mean(flood));
    seen
}

#[test]
fn the_autopilot_breaks_the_dam_and_leaves_the_caverns() {
    let seen = observed();
    assert!(seen.dam_stood, "the dam stands at first");
    assert!(seen.dam_opened, "the dam was broken");
    assert!(seen.saw_fragment, "the burst dam dropped no Fragment");
    let frames = seen.left_after.expect("the hero left the caverns");
    assert!((45 * 60..=60 * 60).contains(&frames), "the piece lasts 45 to 60 s: {} s", frames / 60);
}

#[test]
fn the_flood_drowns_the_fungus_and_the_light_near_it_falls() {
    let seen = observed();
    assert!(seen.drowned_light.len() >= 4, "the flood drowned at least four fungus: {:?}", seen.drowned_light);
    for &(at, was, now) in &seen.drowned_light {
        assert!(was > 0.05, "a fungus at {at} lights its ledge before the flood: {was}");
        assert!(now < was * 0.6, "the light by the fungus at {at} fell from {was} to {now}");
    }
}

#[test]
fn the_flood_carries_the_spores_along_its_path() {
    let seen = observed();
    let ((before, n_before), (flood, n_flood)) = (seen.spores_before, seen.spores_flood);
    assert!(n_before > 20 && n_flood > 20, "spores were seen before and during the flood: {n_before}, {n_flood}");
    assert!(before.abs() < 0.1, "before the dam broke the spores drift idly: mean sideways speed {before}");
    assert!(flood < -0.25, "the flood carries the spores toward the basin: mean sideways speed {flood}");
}

#[test]
fn every_striking_moment_of_the_caverns_is_photographed_once_in_order() {
    let seen = observed();
    let mine: Vec<&str> = seen.moments.iter().copied().filter(|&m| m != "arrive").collect();
    assert_eq!(mine, ["glow", "godrays", "flood", "after"]);
}

/// The terrain's materials move by the tick (SPEC 13), so the blast throws its rock, and the
/// sand settles, a little differently for each tick the piece begins at. Entered from the
/// Shaft, the Autopilot once stood at the foot of the sand slope for good, under a fragment of
/// the dam that hung over it.
#[test]
fn the_autopilot_leaves_the_caverns_whatever_tick_it_begins_at() {
    // Ticks the hero stands before the Autopilot takes over; 303, 331 and 400 left it stuck.
    let waits = [0, 37, 151, 303, 331, 400, 509, 777];
    let left: Vec<(u32, Option<u32>)> = std::thread::scope(|s| {
        let runs: Vec<_> = waits.iter().map(|&wait| s.spawn(move || (wait, left_after_waiting(wait)))).collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let stuck: Vec<u32> = left.iter().filter(|(_, left)| left.is_none()).map(|&(wait, _)| wait).collect();
    assert!(stuck.is_empty(), "the Autopilot never left the caverns after waiting {stuck:?} ticks: {left:?}");
}

/// Frames the Autopilot plays until the journey leaves the caverns, begun after the hero
/// has stood for `wait` ticks; `None` if it never does.
fn left_after_waiting(wait: u32) -> Option<u32> {
    let mut h = hourglass::headless_at(Some("caverns"), 1, true).unwrap();
    for _ in 0..wait {
        h.step();
    }
    let mut pilot = hourglass::autopilot::Autopilot::default();
    for frame in 0..LONGEST {
        pilot.drive(&mut h);
        h.step();
        if h.engine.game.journey.phase != Phase::Piece(caverns()) {
            return Some(frame + 1);
        }
    }
    None
}

#[test]
fn a_save_taken_mid_flood_loads_into_a_fresh_game_that_plays_on_the_same() {
    let mut h = hourglass::headless_at(Some("caverns"), 1, true).unwrap();
    let mut pilot = hourglass::autopilot::Autopilot::default();
    // Into the flood: the dam is down and the water is running.
    let mut since = 0;
    while since < 40 {
        pilot.drive(&mut h);
        h.step();
        since += piece(&h).is_some_and(Caverns::broken) as u32;
        assert!(h.engine.time.tick < LONGEST as u64, "the dam never broke");
    }
    let save = h.engine.save_world().unwrap();
    // A game at the opening title, which has never built the caverns.
    let mut fresh = hourglass::headless().unwrap();
    fresh.engine.load_world(&save).unwrap();
    assert_eq!(hourglass::state_hash(&fresh), hourglass::state_hash(&h));
    for frame in 0..180 {
        for g in [&mut h, &mut fresh] {
            g.engine.input.set_key(Key::D, false);
            g.step();
        }
        assert_eq!(hourglass::state_hash(&fresh), hourglass::state_hash(&h), "the loaded game went another way at frame {frame}");
    }
}

#[test]
fn holding_the_hourglass_after_the_break_brings_the_dam_and_its_water_back() {
    let mut h = hourglass::headless_at(Some("caverns"), 1, true).unwrap();
    let mut pilot = hourglass::autopilot::Autopilot::default();
    let spots = *piece(&h).unwrap().spots();
    let dam = (Vec2::from(spots.dam_min) + Vec2::from(spots.dam_max)) * 0.5;
    // Halfway down the reservoir, behind the dam.
    let reservoir = Vec2::new(spots.dam_max[0] + 24.0, spots.dam_max[1] - 30.0);
    let wet = |h: &Game, at: Vec2| h.engine.world.terrain.as_ref().is_some_and(|t| t.liquid(at));
    assert!(wet(&h, reservoir), "the reservoir is full at first");
    // Five seconds into the flood: the reservoir has emptied into the basin.
    let mut since = 0;
    while since < 300 {
        pilot.drive(&mut h);
        h.step();
        since += piece(&h).is_some_and(Caverns::broken) as u32;
        assert!(h.engine.time.tick < LONGEST as u64, "the dam never broke");
    }
    assert!(!wet(&h, reservoir), "the reservoir emptied");
    for key in [Key::A, Key::D, Key::Space, Key::J, Key::K] {
        h.engine.input.set_key(key, false);
    }
    // Hold the hourglass for six seconds: back past the break.
    h.engine.input.set_key(Key::R, true);
    for _ in 0..360 {
        h.step();
    }
    assert!(h.engine.time.is_rewinding(), "time is still going back");
    let c = piece(&h).unwrap();
    assert!(!c.broken(), "the piece is back before the break");
    assert!(h.engine.world.terrain.as_ref().is_some_and(|t| t.solid(dam)), "the dam stands again");
    assert!(wet(&h, reservoir), "the water is back behind it");
}
