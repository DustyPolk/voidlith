//! Hourglass, set piece 2: the Shaft. Started directly, the Autopilot
//! digs through gravel and blasts through rock to the bottom of the shaft and leaves by the
//! exit; one bomb brings the whole sand pocket down; a beetle flees a bomb's noise. The play
//! replays from its input, and a save taken in the middle of it plays on the same.

#[path = "../examples/hourglass/main.rs"]
#[allow(dead_code)]
mod hourglass;

use hourglass::journey::Phase;
use hourglass::shaft::{Rect, Shaft};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::input::InputLog;
use std::sync::OnceLock;

/// The Shaft's index in the journey.
const SHAFT: usize = 1;
/// The longest the piece may take under the Autopilot: a minute and a half, to call it stuck.
const STUCK: u64 = 90 * 60;

fn shaft(h: &HeadlessGame<hourglass::Hourglass>) -> &Shaft {
    h.engine.game.journey.piece.as_ref().and_then(|p| p.as_any().downcast_ref::<Shaft>()).expect("the shaft is running")
}

/// Grains of sand in a rectangle of the terrain.
fn sand_in(h: &HeadlessGame<hourglass::Hourglass>, r: Rect) -> u32 {
    let t = h.engine.world.terrain.as_ref().expect("the shaft's terrain");
    let mut sand = 0;
    for y in r.min.y as i32..r.max.y as i32 {
        for x in r.min.x as i32..r.max.x as i32 {
            sand += (t.material_at(x, y) == Some(Material::Sand)) as u32;
        }
    }
    sand
}

/// A beetle as the play left it: where it lived, what it heard and fled, and where it is.
struct Fled {
    home: Vec2,
    heard: Option<Vec2>,
    hidden: bool,
    at: Vec2,
}

/// What one Autopilot play of the Shaft did, from its first tick to the tick the journey
/// began to fade out of it.
struct Played {
    /// Ticks the piece took.
    ticks: u64,
    /// Where the hero's feet were when the piece was done, and the exit's rectangle.
    end: Vec2,
    exit: Rect,
    blasts: u32,
    /// Where each bomb went off: where the bombs were in the tick before each blast.
    blasts_at: Vec<Vec2>,
    /// Sand in the pocket before and after.
    pocket_before: u32,
    pocket_after: u32,
    /// At least one Fragment fell from the rubble door.
    door_fragment: bool,
    beetles: Vec<Fled>,
    /// The moments the piece photographed, in order.
    moments: Vec<&'static str>,
    input: InputLog,
    hashes: Vec<u64>,
}

fn played() -> &'static Played {
    static PLAYED: OnceLock<Played> = OnceLock::new();
    PLAYED.get_or_init(|| {
        let mut h = hourglass::headless_at(Some("shaft"), 1, true).unwrap();
        h.engine.record_input(STUCK as usize);
        let mut pilot = hourglass::autopilot::Autopilot::default();
        let pocket = shaft(&h).spots().pocket;
        let door = shaft(&h).spots().door;
        let pocket_before = sand_in(&h, pocket);
        let (mut blasts_at, mut moments, mut hashes, mut bombs) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut door_fragment = false;
        loop {
            pilot.drive(&mut h);
            let blasts = h.engine.game.stage.hero.blasts;
            h.step();
            hashes.push(hourglass::state_hash(&h));
            door_fragment |= h.engine.world.solids.iter().any(|(_, s)| {
                s.fragment && s.pos.x as f32 >= door.min.x - 4.0 && s.pos.x as f32 <= door.max.x + 4.0 && s.pos.y as f32 >= door.min.y - 4.0 && s.pos.y as f32 <= door.max.y + 8.0
            });
            let g = &h.engine.game;
            assert_eq!(g.journey.phase, Phase::Piece(SHAFT), "the shaft was left without a fade");
            if g.stage.hero.blasts > blasts {
                blasts_at.extend(bombs.iter().filter(|&&(id, _)| h.engine.actors.get(id).is_none()).map(|&(_, at)| at));
            }
            bombs = h.engine.actors.iter().filter(|(_, a)| a.sheet == Some(g.stage.art.bomb)).map(|(id, a)| (id, a.center())).collect::<Vec<(ActorId, Vec2)>>();
            moments.extend(g.stage.moments.iter().map(|&(_, m)| m));
            if g.journey.next.is_some() {
                break;
            }
            assert!(g.stage.ticks() < STUCK, "the Autopilot is stuck in the shaft at {:?}", g.stage.hero_at());
        }
        let s = shaft(&h);
        let beetles = s
            .beetles()
            .into_iter()
            .zip(s.spots().beetles)
            .map(|((id, fled, hidden), home)| Fled {
                home,
                heard: fled.map(|(_, from)| from),
                hidden,
                at: id.and_then(|id| h.engine.actors.get(id)).map_or(home, |a| a.pos),
            })
            .collect();
        let g = &h.engine.game;
        Played {
            ticks: g.stage.ticks(),
            end: g.stage.hero_at(),
            exit: s.spots().exit,
            blasts: g.stage.hero.blasts,
            blasts_at,
            pocket_before,
            pocket_after: sand_in(&h, pocket),
            door_fragment,
            beetles,
            moments,
            input: h.engine.stop_recording().expect("the play's input"),
            hashes,
        }
    })
}

#[test]
fn the_autopilot_digs_and_blasts_down_the_shaft_and_leaves_by_the_exit() {
    let p = played();
    assert!(p.exit.contains(p.end), "done at {:?}, not in the exit {:?}", p.end, p.exit);
    assert!(p.blasts >= 2, "only {} bombs went off", p.blasts);
    assert!(p.door_fragment, "the rubble door dropped no Fragment");
    let seconds = p.ticks as f32 / 60.0;
    assert!((45.0..=60.0).contains(&seconds), "the piece took {seconds:.1} s");
}

#[test]
fn one_bomb_brings_the_whole_sand_pocket_down() {
    let p = played();
    assert!(p.pocket_before >= 8000, "the pocket held only {} grains", p.pocket_before);
    assert!(p.pocket_after * 20 <= p.pocket_before, "{} of the pocket's {} grains are still in it", p.pocket_after, p.pocket_before);
}

#[test]
fn a_beetle_runs_from_a_bombs_noise_into_its_burrow() {
    let p = played();
    let fled = p.beetles.iter().find(|b| b.heard.is_some_and(|from| p.blasts_at.iter().any(|&blast| blast.distance(from) < 1.0)));
    let b = fled.unwrap_or_else(|| panic!("no beetle fled a blast at {:?}", p.blasts_at));
    let from = b.heard.unwrap();
    assert!(b.hidden, "the beetle never reached its burrow");
    assert!(b.at.distance(from) > b.home.distance(from) + 16.0, "the beetle ran from {:?} to {:?}, no farther from the noise at {from:?}", b.home, b.at);
}

#[test]
fn the_dig_the_dust_and_the_cascade_are_photographed() {
    assert_eq!(played().moments, ["arrive", "dig", "dust", "cascade"]);
}

#[test]
fn the_play_replays_from_its_input() {
    let p = played();
    let replayed = hourglass::autopilot::replay(Some("shaft"), p.input.clone()).unwrap();
    assert_eq!(replayed.len(), p.hashes.len());
    if let Some(at) = replayed.iter().zip(&p.hashes).position(|(a, b)| a != b) {
        panic!("the replay went another way at frame {at}");
    }
}

#[test]
fn a_save_taken_as_the_pocket_comes_down_loads_into_a_fresh_game_that_plays_on_the_same() {
    let mut h = hourglass::headless_at(Some("shaft"), 1, true).unwrap();
    let mut pilot = hourglass::autopilot::Autopilot::default();
    while shaft(&h).deck_broke().is_none_or(|at| h.engine.time.tick < at + 100) {
        pilot.drive(&mut h);
        h.step();
        assert!(h.engine.game.stage.ticks() < STUCK, "the deck never broke");
    }
    let save = h.engine.save_world().unwrap();
    let mut fresh = hourglass::headless_at(Some("shaft"), 1, true).unwrap();
    fresh.engine.load_world(&save).unwrap();
    assert_eq!(hourglass::state_hash(&fresh), hourglass::state_hash(&h));
    for frame in 0..240 {
        for g in [&mut h, &mut fresh] {
            g.engine.input.set_key(Key::D, frame > 30);
            g.step();
        }
        assert_eq!(hourglass::state_hash(&fresh), hourglass::state_hash(&h), "the loaded game went another way at frame {frame}");
    }
}

#[test]
fn the_hourglass_turns_time_back_as_far_as_it_says_while_the_pocket_pours() {
    let mut h = hourglass::headless_at(Some("shaft"), 1, true).unwrap();
    let mut pilot = hourglass::autopilot::Autopilot::default();
    // Late in the cascade, when more sand has moved in the last ten seconds than the edit
    // log keeps.
    while shaft(&h).deck_broke().is_none_or(|at| h.engine.time.tick < at + 450) {
        pilot.drive(&mut h);
        h.step();
        assert!(h.engine.game.stage.ticks() < STUCK, "the deck never broke");
    }
    let (from, reach) = (h.engine.time.tick, h.engine.time.rewind_range());
    assert!(reach > 60, "the hourglass reaches only {reach} ticks back");
    h.engine.input.set_key(hourglass::player::Verb::Hourglass.key(), true);
    let mut ticks = Vec::new();
    for _ in 0..300 {
        h.step();
        ticks.push(h.engine.time.tick);
    }
    assert!(ticks.windows(2).all(|w| w[1] <= w[0]), "time went forward while held: {ticks:?}");
    assert_eq!(ticks[299], from - reach, "held for five seconds, time should stand at the oldest moment it said it could reach");
}
