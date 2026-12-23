//! Footprints (SPEC.md sections 13.3 and 15.4): an actor that presses snow
//! leaves a trail of dips where its feet were, the snow pushed aside through the terrain's
//! edit log, so that a rewind puts it back; an actor that does not press is as before.
#![cfg(all(feature = "sim-world", feature = "sim-actors"))]

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;

const ROCK: [u8; 4] = [100, 92, 84, 255];
const SNOW: [u8; 4] = [236, 242, 250, 255];
/// The snow's surface: rock from row 60, snow on it from row 52.
const SURFACE: i32 = 52;
const START: f32 = 20.0;
const END: f32 = 120.0;

#[derive(Clone)]
struct Walker {
    walker: ActorId,
}

impl Walker {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(|_, y| match y {
            60.. => Some((ROCK, Material::Rock)),
            52.. => Some((SNOW, Material::Snow)),
            _ => None,
        });
        ctx.world.keep_edits(1 << 16);
        let walker = ctx.actors.spawn(Actor::at(Vec2::new(START, SURFACE as f32))).unwrap();
        Walker { walker }
    }
}

impl Game for Walker {
    /// Walks right at half a pixel a tick until `END`; R asks for a rewind of 600 ticks.
    fn update(&mut self, ctx: &mut Ctx) {
        if let Some(a) = ctx.actors.get_mut(self.walker) {
            a.vel.x = if a.pos.x < END { 0.5 } else { 0.0 };
        }
        if ctx.input.key_pressed(Key::R) {
            ctx.time.rewind(600);
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(80.0, 45.0));
    }
}

/// A game whose walker was never told how deep it presses.
fn untouched() -> HeadlessGame<Walker> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    HeadlessGame::new(&cfg, 1, Walker::init).unwrap()
}

fn game(press: u8) -> HeadlessGame<Walker> {
    let mut h = untouched();
    let walker = h.engine.game.walker;
    h.engine.actors.set_press(walker, press);
    h
}

/// The row of the top of each column's snow or rock.
fn tops(h: &HeadlessGame<Walker>) -> Vec<i32> {
    let t = h.engine.world.terrain.as_ref().unwrap();
    (0..160).map(|x| (0..90).find(|&y| t.material_at(x, y).is_some()).unwrap_or(90)).collect()
}

fn snow(h: &HeadlessGame<Walker>) -> usize {
    let t = h.engine.world.terrain.as_ref().unwrap();
    (0..160).flat_map(|x| (0..90).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Snow)).count()
}

/// Steps until the walker has stopped at `END`, and a second more for the snow to settle.
fn walk(h: &mut HeadlessGame<Walker>) {
    for _ in 0..(2.0 * (END - START)) as usize + 60 {
        h.step();
    }
}

#[test]
fn a_walker_that_presses_leaves_a_trail_of_dips_where_its_feet_were() {
    let mut h = game(2);
    assert_eq!(h.engine.actors.press(h.engine.game.walker), Some(2));
    let before = snow(&h);
    let dir = "target/shots/68c";
    std::fs::create_dir_all(dir).unwrap();
    walk(&mut h);
    h.save_final(format!("{dir}/test_trail.png")).unwrap();
    let tops = tops(&h);
    let a = *h.engine.actors.get(h.engine.game.walker).unwrap();
    // Where its feet were: the columns its box covered on the way, but not where it stands now.
    let walked = (START - a.half_width) as usize..(END - a.half_width) as usize;
    let dips: Vec<usize> = walked.clone().filter(|&x| tops[x] > SURFACE).collect();
    assert!(dips.len() >= 25, "dips along the trail at {dips:?}");
    assert!(dips.iter().all(|&x| tops[x] == SURFACE + 2), "each dip is as deep as it presses: {:?}", &tops[walked.clone()]);
    // The dips come in prints with snow between them, so the trail is not one trench.
    assert!(walked.clone().filter(|&x| tops[x] <= SURFACE).count() >= 50, "snow between the prints: {:?}", &tops[walked.clone()]);
    // Ahead of it, and a print's width of pushed snow before where it started, the snow is as it lay.
    assert!(tops[..walked.start - 2 * a.half_width as usize].iter().chain(&tops[(END + a.half_width) as usize + 1..]).all(|&y| y == SURFACE), "{tops:?}");
    // Pushed aside, not taken away; and the walker walks on the snow, not in it.
    assert_eq!(snow(&h), before);
    assert!(a.on_ground && a.pos.y <= SURFACE as f32, "it stands on the snow at {}", a.pos);
}

#[test]
fn a_rewind_puts_the_snow_back() {
    let mut h = game(2);
    h.engine.keep_rewind(600);
    let lay = tops(&h);
    let hash = h.engine.state_hash();
    walk(&mut h);
    assert_ne!(tops(&h), lay, "the walk left a trail");
    h.engine.input.set_key(Key::R, true);
    h.step();
    h.engine.input.set_key(Key::R, false);
    assert_eq!(h.engine.time.tick, 0, "back to where it started");
    assert_eq!(tops(&h), lay, "the snow is as it lay");
    assert_eq!(h.engine.state_hash(), hash);
    // And it walks the same trail again.
    let mut again = game(2);
    walk(&mut again);
    walk(&mut h);
    assert_eq!(tops(&h), tops(&again));
    assert_eq!(h.engine.state_hash(), again.engine.state_hash());
}

#[test]
fn a_walker_that_does_not_press_changes_nothing() {
    let (mut pressed_none, mut never_set) = (untouched(), untouched());
    // Set to 2 and back to 0: an actor at 0 is as one that never set it, hash included.
    let walker = pressed_none.engine.game.walker;
    pressed_none.engine.actors.set_press(walker, 2);
    pressed_none.engine.actors.set_press(walker, 0);
    let lay = tops(&never_set);
    walk(&mut pressed_none);
    walk(&mut never_set);
    assert_eq!(tops(&never_set), lay, "no prints");
    assert_eq!(pressed_none.engine.state_hash(), never_set.engine.state_hash());
}

#[test]
fn the_press_depth_is_in_the_state_hash_and_snapshots() {
    let (mut a, b) = (game(2), game(0));
    assert_ne!(a.engine.state_hash(), b.engine.state_hash(), "a depth that is not 0 is hashed");
    let saved = a.engine.snapshot();
    let walker = a.engine.game.walker;
    a.engine.actors.set_press(walker, 0);
    a.engine.restore(&saved).unwrap();
    assert_eq!(a.engine.actors.press(walker), Some(2));
    // And it presses again after the restore, as one that was never set to 0.
    let mut again = game(2);
    walk(&mut a);
    walk(&mut again);
    assert_eq!(tops(&a), tops(&again));
    assert_eq!(a.engine.state_hash(), again.engine.state_hash());
}

#[cfg(feature = "save")]
#[test]
fn a_world_save_keeps_the_press_depth() {
    let mut a = game(3);
    let save = a.engine.save_world_cpu().unwrap();
    let mut b = untouched();
    b.engine.load_world(&save).unwrap();
    let walker = b.engine.game.walker;
    assert_eq!(b.engine.actors.press(walker), Some(3));
    assert_eq!(b.engine.state_hash(), a.engine.state_hash());
    // The loaded walker presses as the saved one does.
    walk(&mut a);
    walk(&mut b);
    assert_ne!(tops(&b), tops(&untouched()), "a trail");
    assert_eq!(tops(&b), tops(&a));
    assert_eq!(b.engine.state_hash(), a.engine.state_hash());
}
