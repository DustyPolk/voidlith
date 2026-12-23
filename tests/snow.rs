//! Snow that piles (SPEC.md sections 13.3 and 15.5): a snow material, a
//! light powder that piles steeper than sand and melts to water by heat; snowflakes that
//! land on open ground add it there; rain melts it; and the wind blows it along where it
//! lies open to the sky, so that it drifts into the lee of a wall.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::weather::Readings;

#[derive(Clone)]
struct Empty;

impl Empty {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.keep_edits(1 << 16);
        Empty
    }
}

impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(80.0, 45.0));
    }
}

const ROCK: [u8; 4] = [100, 92, 84, 255];
const SNOW: [u8; 4] = [236, 242, 250, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];

type World = fn(u32, u32) -> Option<([u8; 4], Material)>;

/// A game seen at 160 by 90, its weather's focus the middle of the view, with a terrain
/// made by `world`.
fn game(world: World) -> HeadlessGame<Empty> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 16384, max_streaks: 4096, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(world);
    h.engine.weather.set_focus(Vec2::new(80.0, 45.0));
    h
}

fn terrain(h: &HeadlessGame<Empty>) -> &Terrain {
    h.engine.world.terrain.as_ref().unwrap()
}

/// How many pixels of `m` lie in columns `xs`, rows `ys`.
fn count(h: &HeadlessGame<Empty>, m: Material, xs: std::ops::Range<i32>, ys: std::ops::Range<i32>) -> usize {
    let t = terrain(h);
    xs.flat_map(|x| ys.clone().map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(m)).count()
}

/// Snowing steadily in still air, -8 °C.
const SNOWFALL: Readings = Readings { cover: 1.0, rain: 0.5, wind: Vec2::ZERO, gust: 0.0, storm: 0.0, wetness: 0.0, cold: 0.75 };

/// A floor at row 80; two open ledges, one high (x 20 to 50, rows 40 to 43) and one low
/// (x 58 to 78, rows 62 to 63); and a roof (x 96 to 156, rows 46 to 49) on a post at its
/// left end, open to the right, over the floor.
fn ledges(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let high = (20..50).contains(&x) && (40..44).contains(&y);
    let low = (58..78).contains(&x) && (62..64).contains(&y);
    let roof = (96..156).contains(&x) && (46..50).contains(&y);
    let post = (96..99).contains(&x) && y >= 46;
    (y >= 80 || high || low || roof || post).then_some((ROCK, Material::Rock))
}

#[test]
fn a_minute_of_snowfall_lies_on_every_open_ledge_and_none_under_a_roof() {
    let mut h = game(ledges);
    h.engine.weather.set(SNOWFALL);
    h.step();
    let dir = "target/shots/68b";
    std::fs::create_dir_all(dir).unwrap();
    h.save_final(format!("{dir}/ledges_before.png")).unwrap();
    for _ in 0..3600 {
        h.step();
    }
    h.save_final(format!("{dir}/ledges_after_a_minute.png")).unwrap();
    // On each ledge, on the roof and on the open floor, snow lies across most columns.
    let covered = |xs: std::ops::Range<i32>, top: i32| {
        let t = terrain(&h);
        xs.clone().filter(|&x| t.material_at(x, top - 1) == Some(Material::Snow)).count() as f32 / xs.len() as f32
    };
    for (name, xs, top) in [("high ledge", 22..48, 40), ("low ledge", 60..76, 62), ("roof", 100..154, 46), ("open floor", 4..18, 80)] {
        let share = covered(xs, top);
        assert!(share > 0.8, "snow lies on the {name}: {share:.2} of it covered");
    }
    // None under the roof, well in from its open end.
    let under = count(&h, Material::Snow, 100..148, 50..80);
    assert_eq!(under, 0, "no snow under the roof");
    // It is snow, not water: nothing melted in the cold.
    assert_eq!(count(&h, Material::Water, 0..160, 0..90), 0);
    // And the snow counts against the rain's budget, as water does.
    let snow = count(&h, Material::Snow, 0..160, 0..90);
    assert!(snow > 300, "{snow} pixels of snow");
    assert_eq!(h.engine.weather.rain_water() as usize, snow);
}

/// A floor at row 80, with a sand heap and a snow heap poured in a column of 24 at x 40 and
/// x 120.
fn two_columns(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    if y >= 80 {
        Some((ROCK, Material::Rock))
    } else if (56..80).contains(&y) && x == 40 {
        Some((SAND, Material::Sand))
    } else if (56..80).contains(&y) && x == 120 {
        Some((SNOW, Material::Snow))
    } else {
        None
    }
}

#[test]
fn snow_piles_steeper_than_sand() {
    let mut h = game(two_columns);
    h.engine.world.terrain.as_mut().unwrap().set_ambient_heat(3);
    for _ in 0..600 {
        h.step();
    }
    let t = terrain(&h);
    let height = |x: i32, m: Material| (0..80).filter(|&y| t.material_at(x, y) == Some(m)).count();
    let (sand, snow) = (height(40, Material::Sand), height(120, Material::Snow));
    let width = |centre: i32, m: Material| (centre - 30..centre + 30).filter(|&x| height(x, m) > 0).count();
    let (sand_w, snow_w) = (width(40, Material::Sand), width(120, Material::Snow));
    // Both heaps keep all 24 pixels; the snow stands taller on a narrower base.
    assert_eq!(count(&h, Material::Snow, 0..160, 0..90), 24);
    assert!(snow > sand && snow_w < sand_w, "sand {sand} high, {sand_w} wide; snow {snow} high, {snow_w} wide");
    // Its sides step two pixels down for every one along; sand's one for one.
    let steps = |centre: i32, m: Material| (centre - 30..centre + 30).map(|x| height(x, m) as i32).collect::<Vec<_>>().windows(2).map(|w| (w[1] - w[0]).abs()).max().unwrap();
    assert_eq!((steps(40, Material::Sand), steps(120, Material::Snow)), (1, 2));
}

/// A bank of snow on a floor at row 80, 4 pixels deep across the whole width.
fn snow_bank(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let _ = x;
    if y >= 80 {
        Some((ROCK, Material::Rock))
    } else if y >= 76 {
        Some((SNOW, Material::Snow))
    } else {
        None
    }
}

#[test]
fn snow_near_a_torch_melts_to_water_and_rain_melts_it_too() {
    let mut h = game(snow_bank);
    h.engine.weather.set(Readings { cold: 0.75, ..Default::default() });
    // A torch held over the snow at x 40: the game warms what is round its flame each tick.
    let torch = Vec2::new(40.0, 72.0);
    for _ in 0..300 {
        h.engine.world.terrain.as_mut().unwrap().heat_circle(torch, 5.0, 40);
        h.step();
    }
    let near = count(&h, Material::Snow, 34..47, 0..80);
    let far = count(&h, Material::Snow, 100..113, 0..80);
    assert_eq!(far, 13 * 4, "snow far from the torch stays");
    assert!(near < far / 2, "snow by the torch melted: {near} of {far} left");
    assert!(count(&h, Material::Water, 20..60, 0..80) > 0, "to water");

    // Rain, where it is not cold enough to snow, melts the snow it lands on.
    let mut h = game(snow_bank);
    let before = count(&h, Material::Snow, 0..160, 0..80);
    h.engine.weather.set(Readings { cover: 1.0, rain: 1.0, cold: 0.3, ..Default::default() });
    for _ in 0..600 {
        h.step();
    }
    let after = count(&h, Material::Snow, 0..160, 0..80);
    assert!(after < before - 100, "rain melted snow: {before} to {after}");
    // Snow does not melt in the cold by itself.
    let mut h = game(snow_bank);
    h.engine.weather.set(Readings { cover: 1.0, cold: 0.75, ..Default::default() });
    for _ in 0..600 {
        h.step();
    }
    assert_eq!(count(&h, Material::Snow, 0..160, 0..80), before);
}

/// A floor at row 80 with a wall 3 pixels thick and 7 high at x 78 to 80, and snow 3
/// pixels deep on both sides of it.
fn walled(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    if y >= 80 || ((78..81).contains(&x) && y >= 73) {
        Some((ROCK, Material::Rock))
    } else if y >= 77 {
        Some((SNOW, Material::Snow))
    } else {
        None
    }
}

#[test]
fn wind_drifts_snow_into_the_lee_of_a_wall() {
    let mut h = game(walled);
    let gale = Readings { cover: 0.3, wind: Vec2::new(1.5, 0.0), cold: 0.75, ..Default::default() };
    h.engine.weather.set(gale);
    let total = count(&h, Material::Snow, 0..160, 0..80);
    let lee = |h: &HeadlessGame<Empty>| count(h, Material::Snow, 81..89, 0..80);
    let upwind = |h: &HeadlessGame<Empty>| count(h, Material::Snow, 4..40, 0..80);
    let (lee0, upwind0) = (lee(&h), upwind(&h));
    let dir = "target/shots/68b";
    std::fs::create_dir_all(dir).unwrap();
    h.step();
    h.save_final(format!("{dir}/drift_before.png")).unwrap();
    for _ in 0..7200 {
        h.step();
    }
    h.save_final(format!("{dir}/drift_after_two_minutes_of_wind.png")).unwrap();
    let (lee1, upwind1) = (lee(&h), upwind(&h));
    assert!(lee1 > lee0 * 3 / 2, "snow drifted into the lee: {lee0} to {lee1}");
    // Deepest against the wall.
    let t = terrain(&h);
    let depth = |x: i32| (0..80).filter(|&y| t.material_at(x, y) == Some(Material::Snow)).count();
    assert!(depth(81) >= 6 && depth(81) > depth(88), "a drift against the wall: {:?}", (81..89).map(depth).collect::<Vec<_>>());
    assert!(upwind1 < upwind0 * 3 / 4, "and was blown off the open ground upwind: {upwind0} to {upwind1}");
    // Blowing moves snow, and makes or loses none.
    assert_eq!(count(&h, Material::Snow, 0..160, 0..80), total);

    // In still air it lies where it is.
    let mut h = game(walled);
    h.engine.weather.set(Readings { wind: Vec2::ZERO, ..gale });
    for _ in 0..600 {
        h.step();
    }
    assert_eq!((lee(&h), upwind(&h)), (lee0, upwind0));
}

#[test]
fn snow_is_deterministic_and_a_rewind_puts_it_back() {
    let run = || {
        let mut h = game(ledges);
        h.engine.weather.set(Readings { wind: Vec2::new(0.8, 0.0), gust: 0.4, ..SNOWFALL });
        h
    };
    let (mut a, mut b) = (run(), run());
    for _ in 0..300 {
        a.step();
        b.step();
    }
    assert_eq!(a.engine.state_hash(), b.engine.state_hash());
    let saved = a.engine.snapshot();
    let (hash, snow) = (a.engine.state_hash(), count(&a, Material::Snow, 0..160, 0..90));
    for _ in 0..600 {
        a.step();
    }
    assert!(count(&a, Material::Snow, 0..160, 0..90) > snow, "more snow fell");
    a.engine.restore(&saved).unwrap();
    assert_eq!(count(&a, Material::Snow, 0..160, 0..90), snow);
    assert_eq!(a.engine.state_hash(), hash);
    for _ in 0..600 {
        a.step();
        b.step();
    }
    assert_eq!(a.engine.state_hash(), b.engine.state_hash());
}
