//! Set piece 4 of the Tech Demo, the Forge, played by its Autopilot from its start:
//! the slow time bubble over the lavafall, the plate held by an echo, the cave-in turned
//! back with the hourglass, and the way out.

#[path = "../examples/hourglass/main.rs"]
#[allow(dead_code)]
mod hourglass;

use hourglass::forge::{Forge, Layout};
use hourglass::journey::Phase;
use voidlith::prelude::*;
use std::sync::OnceLock;

/// The Forge's place in the journey.
const FORGE: usize = 3;
/// The most frames the Forge may take under the Autopilot: a minute and a half.
const LONGEST: u32 = 90 * 60;

/// One frame of the Autopilot's play, as the test sees it after the step.
#[derive(Clone, Copy, Debug)]
struct Seen {
    tick: u64,
    hero: Vec2,
    /// How fast time runs where the hero stands.
    rate: f32,
    rewinding: bool,
    /// The engine's state hash.
    hash: u64,
    hurts: u32,
    /// Where the echo stands, if there is one.
    echo: Option<Vec2>,
    /// Echoes made so far in the piece.
    made: u32,
    /// The roof has fallen, in the world as it is now.
    caved: bool,
    /// Lava in the lavafall's column a little above the bridge, and a little below it.
    pouring: (bool, bool),
}

/// The Forge played once by the Autopilot, shared by the tests.
struct Played {
    frames: Vec<Seen>,
    /// The moments photographed, in order.
    moments: Vec<&'static str>,
    /// The Forge was left for the next piece.
    finished: bool,
    lay: Layout,
    /// Pixels of rock, sand or timber in the air under the cracked roof, two seconds after
    /// it fell.
    hanging: Option<usize>,
    /// Largest Fragment seen falling from the cracked roof.
    largest_roof_fragment: u32,
}

fn played() -> &'static Played {
    static PLAYED: OnceLock<Played> = OnceLock::new();
    PLAYED.get_or_init(|| {
        let mut h = hourglass::headless_at(Some("forge"), 1, true).unwrap();
        let mut pilot = hourglass::autopilot::Autopilot::default();
        let lay = forge(&h).lay;
        let mut run = Played { frames: Vec::new(), moments: Vec::new(), finished: false, lay, hanging: None, largest_roof_fragment: 0 };
        for _ in 0..LONGEST {
            pilot.drive(&mut h);
            h.step();
            let g = &h.engine.game;
            if g.journey.phase != Phase::Piece(FORGE) || g.journey.next.is_some() {
                run.finished = true;
                break;
            }
            let hero = h.engine.actors.get(g.stage.hero.id.unwrap()).map_or(Vec2::ZERO, |a| a.pos);
            let f = forge(&h);
            run.moments.extend(g.stage.moments.iter().map(|m| m.1));
            let terrain = h.engine.world.terrain.as_ref().unwrap();
            let fall = Vec2::new(lay.lavafall.center().x, lay.bridge.min[1]);
            let pouring = (terrain.liquid(fall - Vec2::new(0.0, 30.0)), terrain.liquid(fall + Vec2::new(0.0, 24.0)));
            if f.caved() && !h.engine.time.is_rewinding() {
                for (_, s) in h.engine.world.solids.iter().filter(|(_, s)| s.fragment) {
                    run.largest_roof_fragment = run.largest_roof_fragment.max(s.pixels);
                }
            }
            let fell = run.frames.iter().position(|s| s.caved);
            if run.hanging.is_none() && fell.is_some_and(|at| run.frames.len() == at + 120) {
                run.hanging = Some(hanging(terrain, &lay));
            }
            run.frames.push(Seen {
                tick: h.engine.time.tick,
                hero,
                rate: h.engine.time.rate_at(hero - Vec2::new(0.0, 7.0)),
                rewinding: h.engine.time.is_rewinding(),
                hash: h.engine.state_hash(),
                hurts: g.stage.hero.hurts,
                echo: f.echo().and_then(|e| h.engine.actors.get(e)).map(|a| a.pos),
                made: f.echoes_made(),
                caved: f.caved(),
                pouring,
            });
        }
        run
    })
}

/// Pixels of rock, sand or timber between the cracked roof's lowest edge and 40 pixels above
/// the hall's floor, under the roof.
fn hanging(terrain: &Terrain, lay: &Layout) -> usize {
    let (roof, floor) = (lay.cave_in, lay.plate[1]);
    let solid = |m: Option<Material>| matches!(m, Some(Material::Rock | Material::Sand | Material::Wood | Material::Bedrock));
    (roof.min[0] as i32..roof.max[0] as i32).flat_map(|x| (roof.max[1] as i32..floor as i32 - 40).map(move |y| (x, y))).filter(|&(x, y)| solid(terrain.material_at(x, y))).count()
}

/// The running Forge.
fn forge(h: &voidlith::headless::HeadlessGame<hourglass::Hourglass>) -> &Forge {
    h.engine.game.journey.piece.as_ref().and_then(|p| p.as_any().downcast_ref::<Forge>()).expect("in the Forge")
}

#[test]
fn the_autopilot_walks_through_the_slow_bubble_over_the_lavafall_unhurt() {
    let run = played();
    let slowed: Vec<&Seen> = run.frames.iter().filter(|s| s.rate < 0.5).collect();
    assert!(slowed.len() > 120, "the hero spent only {} frames in the slow bubble", slowed.len());
    let after = slowed.last().unwrap();
    assert_eq!(after.hurts, 0, "the lavafall hurt the hero in the bubble");
    assert!(run.moments.contains(&"forge_bubble"), "no picture of the bubble: {:?}", run.moments);
}

#[test]
fn a_lavafall_pours_through_the_bubble_above_and_below_the_bridge() {
    // Not drops: for most of the walk through the bubble, lava stands in the lavafall's
    // column both over the bridge and under it.
    let run = played();
    let beat: Vec<&Seen> = run.frames.iter().take_while(|s| s.hero.x < run.lay.bubble.max[0]).collect();
    let share = |f: fn(&Seen) -> bool| beat.iter().filter(|s| f(s)).count() as f32 / beat.len() as f32;
    let (above, below) = (share(|s| s.pouring.0), share(|s| s.pouring.1));
    assert!(above > 0.4 && below > 0.4, "lava stood in the lavafall above the bridge in {above:.2} of the frames, below it in {below:.2}");
}

#[test]
fn the_whole_loose_roof_comes_down_and_nothing_is_left_hanging() {
    let run = played();
    assert_eq!(run.hanging, Some(0), "rock, sand or timber still in the air under the roof two seconds after it fell");
}

#[test]
fn an_echo_of_the_hero_holds_the_plate_while_the_hero_goes_through_the_gate() {
    let run = played();
    let (plate, gate) = (Vec2::from(run.lay.plate), run.lay.gate);
    let through = run.frames.iter().find(|s| s.hero.x > gate.max[0] + 4.0).expect("the hero never went through the gate");
    let echo = through.echo.expect("no echo when the hero went through the gate");
    assert!((echo.x - plate.x).abs() < 9.0 && (echo.y - plate.y).abs() < 2.0, "the echo stands at {echo}, not on the plate at {plate}");
    assert_eq!(run.frames.last().unwrap().made, 1, "echoes made in the Forge");
    assert!(run.moments.contains(&"forge_echo_lever"), "no picture of the echo on the plate: {:?}", run.moments);
}

#[test]
fn the_roof_caves_in_on_the_hero_and_the_hourglass_turns_every_grain_back() {
    let run = played();
    let fell = run.frames.iter().position(|s| s.caved).expect("the roof never fell");
    assert!(run.largest_roof_fragment >= 500, "the cracked roof fell as no slab Fragment (largest {} px)", run.largest_roof_fragment);
    let hurts = run.frames[fell - 1].hurts;
    assert!(run.frames[fell..fell + 120].iter().any(|s| s.hurts > hurts), "the cave-in did not hurt the hero");
    let held = fell + run.frames[fell..].iter().position(|s| s.rewinding).expect("the hourglass was not held after the cave-in");
    let let_go = held + run.frames[held..].iter().position(|s| !s.rewinding).expect("the hourglass was never let go");
    let after = run.frames[let_go];
    assert!(!after.caved, "the rewind stopped after the roof fell");
    // The engine's state after the let-go is the one recorded at that tick before the
    // cave-in: every rock, grain and flame is back where it was.
    let before = run.frames[..fell].iter().find(|s| s.tick == after.tick).expect("the rewind went back to before the piece");
    assert_eq!(after.hash, before.hash, "the world at tick {} differs from before the cave-in", after.tick);
    // Then the hero goes out the other way, under the hall, and the roof stays up.
    assert!(run.frames[let_go..].iter().all(|s| !s.caved), "the roof fell again");
    assert!(run.finished, "the hero never reached the way out");
    assert!((45 * 60..=60 * 60).contains(&run.frames.len()), "the Forge took {:.1} s, not 45 to 60", run.frames.len() as f32 / 60.0);
    let order: Vec<&str> = run.moments.iter().copied().filter(|m| m.starts_with("forge_")).collect();
    assert_eq!(order, ["forge_bubble", "forge_echo_lever", "forge_cavein", "forge_rewind"]);
}

#[test]
fn alone_the_hero_opens_the_gate_from_the_plate_but_cannot_reach_it_in_time() {
    let mut h = hourglass::headless_at(Some("forge"), 1, false).unwrap();
    let lay = forge(&h).lay;
    let (plate, gate) = (Vec2::from(lay.plate), lay.gate);
    let hero = |h: &voidlith::headless::HeadlessGame<hourglass::Hourglass>| *h.engine.actors.get(h.engine.game.stage.hero.id.unwrap()).unwrap();
    // Walk right (through the lavafall's bubble, hurt or not) until on the plate.
    let mut frames = 0;
    while hero(&h).pos.x < plate.x {
        h.engine.input.set_key(Key::D, true);
        h.step();
        frames += 1;
        assert!(frames < 2000, "never reached the plate");
    }
    h.engine.input.set_key(Key::D, false);
    for _ in 0..90 {
        h.step();
    }
    assert!(forge(&h).gate_open(), "standing on the plate did not open the gate");
    // Then on to the gate: it shuts first, and stops the hero.
    h.engine.input.set_key(Key::D, true);
    for _ in 0..240 {
        h.step();
    }
    let at = hero(&h).pos;
    assert!(at.x < gate.min[0], "the hero went through the gate alone, to {at}");
    assert!(!forge(&h).gate_open());
}

#[test]
fn a_save_taken_in_the_forge_loads_into_a_fresh_game_that_plays_on_the_same() {
    // Clips draw from a save of the world in a fresh engine. Save once the echo stands
    // on the plate, then play both games on with the same keys, through the gate.
    let mut h = hourglass::headless_at(Some("forge"), 1, true).unwrap();
    let mut pilot = hourglass::autopilot::Autopilot::default();
    while forge(&h).echoes_made() == 0 || h.engine.time.is_rewinding() {
        pilot.drive(&mut h);
        h.step();
        assert!(h.engine.time.tick < 3000, "the Autopilot made no echo");
    }
    let save = h.engine.save_world().unwrap();
    let mut fresh = hourglass::headless_at(Some("forge"), 1, true).unwrap();
    fresh.engine.load_world(&save).unwrap();
    assert_eq!(hourglass::state_hash(&fresh), hourglass::state_hash(&h));
    for frame in 0..300 {
        for g in [&mut h, &mut fresh] {
            for key in [Key::R, Key::J, Key::K, Key::Space, Key::A] {
                g.engine.input.set_key(key, false);
            }
            g.engine.input.set_key(Key::D, frame > 40);
            g.step();
        }
        assert_eq!(hourglass::state_hash(&fresh), hourglass::state_hash(&h), "the loaded game went another way at frame {frame}");
    }
    assert!(forge(&fresh).echo().is_some());
}

#[test]
fn each_set_piece_is_an_engine_level_entered_at_its_entry_point() {
    for (i, entry) in hourglass::journey::PIECES.iter().enumerate() {
        let h = hourglass::headless_at(Some(entry.name), 1, true).unwrap();
        let level = h.engine.world.level().expect("the piece's level is entered");
        assert_eq!((level.path.to_str(), level.entry.as_str()), (Some(entry.art.map), entry.art.entry), "{}", entry.name);
        assert_eq!(h.engine.game.journey.phase, Phase::Piece(i));
        assert!(h.engine.game.journey.piece.is_some(), "{} is set up when the level is entered", entry.name);
        assert_eq!(h.engine.game.stage.began, 0);
    }
}
