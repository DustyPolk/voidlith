//! Light the game can read (SPEC.md section 9.4): `ctx.light_at` and
//! Lua's `world.light_at` sum, on the CPU and from the game's state only, the light that
//! reaches a point, with a shadow from the solid ground between the point and each light.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::lights::LightId;
use voidlith::gfx::BufferView;

const W: u32 = 160;
const H: u32 = 96;
const AMBIENT: Color = Color::linear(0.02, 0.02, 0.03);

fn config() -> Config {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    cfg
}

/// A dark room: rock floor and ceiling, a wall on each side, and `solid` for anything more,
/// with a lit back wall to show light.
fn room(ctx: &mut Ctx, solid: fn(i32, i32) -> bool) {
    let s = &mut ctx.gfx.settings;
    s.lighting = true;
    s.ambient = AMBIENT;
    (s.sky_top, s.sky_bottom) = (Color::BLACK, Color::BLACK);
    let t = ctx.world.create_terrain(W + 16, H + 16, Vec2::new(-8.0, -8.0), 10);
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32 - 8, y as i32 - 8);
        (y >= 80 || y < 8 || x < 6 || x >= W as i32 - 6 || solid(x, y)).then_some(([120, 110, 100, 255], Material::Rock))
    });
    ctx.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([180, 180, 190]));
}

/// The light buffer at a view pixel, its three channels summed.
fn drawn(h: &HeadlessGame<impl Game>, x: u32, y: u32) -> u32 {
    let (w, _, px) = h.engine.renderer.read_buffer(BufferView::Light);
    let i = ((y * w + x) * 4) as usize;
    px[i] as u32 + px[i + 1] as u32 + px[i + 2] as u32
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

/// A wall down the middle of the room, from x 76 to 84, with a lamp left of it.
#[derive(Clone)]
struct Wall;

const LAMP: Vec2 = Vec2::new(66.0, 40.0);

impl Wall {
    fn init(ctx: &mut Ctx) -> Self {
        room(ctx, |x, _| (76..84).contains(&x));
        ctx.lights.place(Light::point(LAMP, 60.0).color(Color::hex(0xffd890)).intensity(1.5)).unwrap();
        Wall
    }
}

impl Game for Wall {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
}

#[test]
fn a_wall_shades_the_light_read_behind_it() {
    let mut h = HeadlessGame::new(&config(), 1, Wall::init).unwrap();
    h.step();
    std::fs::create_dir_all("target/shots/67c2").unwrap();
    h.save_final("target/shots/67c2/wall.png").unwrap();
    // Two points as far from the lamp, one on its side of the wall and one behind it.
    let (near, behind) = (LAMP - Vec2::new(20.0, 0.0), LAMP + Vec2::new(20.0, 0.0));
    let (lit, shaded) = (h.engine.light_at(near), h.engine.light_at(behind));
    assert!(lit.luma() > 0.5, "the lamp's side is lit: {lit:?}");
    assert!(close(shaded.luma(), AMBIENT.luma()), "behind the wall only the ambient light is left: {shaded:?}");
    // Its colour is the lamp's, a warm white: more red than blue.
    assert!(lit.r > lit.b);
    // The reading falls off with distance as the light pass does: (1 - (d/r)^2)^2.
    let at_30 = h.engine.light_at(LAMP - Vec2::new(30.0, 0.0)).luma() - AMBIENT.luma();
    let expected = Color::hex(0xffd890).luma() * 1.5 * (1.0 - 0.25f32).powi(2);
    assert!((at_30 - expected).abs() < 1e-3, "{at_30} against {expected}");
    // Past its radius, nothing of it.
    assert!(close(h.engine.light_at(LAMP - Vec2::new(60.0, -10.0)).luma(), AMBIENT.luma()));
    // The drawn picture agrees: the lamp's side of the wall is lit, the far side is not.
    let at = |p: Vec2| drawn(&h, p.x as u32 + 8, p.y as u32 + 8);
    assert!(at(near) > at(behind) + 100, "drawn: {} against {}", at(near), at(behind));
}

/// A guard at the middle of the room with a lantern: a spot shining right.
#[derive(Clone)]
struct Lantern {
    guard: ActorId,
}

impl Lantern {
    fn init(ctx: &mut Ctx) -> Self {
        room(ctx, |_, _| false);
        let guard = Actor {
            gravity: 0.0,
            collides: false,
            height: 16.0,
            light_radius: 70.0,
            light_color: Color::hex(0xffd890),
            light_intensity: 1.6,
            light_angle: 0.35,
            light_dir: Vec2::X,
            ..Actor::at(Vec2::new(80.0, 80.0))
        };
        Lantern { guard: ctx.actors.spawn(guard).unwrap() }
    }
}

impl Game for Lantern {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
}

#[test]
fn a_carried_spot_lights_what_it_points_at_and_not_what_is_behind_it() {
    let mut h = HeadlessGame::new(&config(), 1, Lantern::init).unwrap();
    h.step();
    // The lantern hangs at the guard's chest, 0.6 of its height up: y 70.4.
    let (ahead, behind, aside) = (Vec2::new(110.0, 70.0), Vec2::new(50.0, 70.0), Vec2::new(80.0, 40.0));
    let read = |h: &HeadlessGame<Lantern>, p: Vec2| h.engine.light_at(p).luma();
    assert!(read(&h, ahead) > 0.5, "ahead of the lantern: {}", read(&h, ahead));
    assert!(close(read(&h, behind), AMBIENT.luma()), "behind it: {}", read(&h, behind));
    assert!(close(read(&h, aside), AMBIENT.luma()), "above it, out of its cone: {}", read(&h, aside));
    let ctx = h.engine.ctx();
    assert!(close(ctx.light_at(ahead).luma(), read(&h, ahead)), "Ctx and Engine read the same");

    // Turned round, the sides swap.
    let guard = h.engine.game.guard;
    h.engine.actors.get_mut(guard).unwrap().light_dir = -Vec2::X;
    assert!(read(&h, behind) > 0.5 && close(read(&h, ahead), AMBIENT.luma()));
    // Lights `draw` passes to the frame are looks, and are not read.
    h.render();
    assert!(close(read(&h, ahead), AMBIENT.luma()));
}

/// Every source of light the game state holds: a fire on an actor, a flash, the sun.
#[derive(Clone)]
struct Sources;

impl Sources {
    fn init(ctx: &mut Ctx) -> Self {
        // A slab of rock hangs over the right half, from y 30 to 34.
        room(ctx, |x, y| x >= 100 && (30..34).contains(&y));
        Sources
    }
}

impl Game for Sources {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
}

#[test]
fn flashes_fires_and_the_sun_are_read_too() {
    let mut h = HeadlessGame::new(&config(), 1, Sources::init).unwrap();
    h.step();
    let p = Vec2::new(40.0, 60.0);
    let dark = h.engine.light_at(p).luma();
    assert!(close(dark, AMBIENT.luma()));

    // A flash, fading over its ticks.
    h.engine.fx.flash(p + Vec2::new(10.0, 0.0), 40.0, Color::WHITE, 2.0, 10);
    let first = h.engine.light_at(p).luma();
    assert!(first > dark + 1.0, "a flash beside it: {first}");
    h.step();
    h.step();
    let later = h.engine.light_at(p).luma();
    assert!(later < first && later > dark, "it fades: {first} then {later}");
    for _ in 0..12 {
        h.step();
    }
    assert!(close(h.engine.light_at(p).luma(), dark), "and is gone");

    // An actor on fire gives light, and none once it is out.
    let id = h.engine.actors.spawn(Actor { gravity: 0.0, collides: false, flammability: 1.0, ..Actor::at(Vec2::new(60.0, 70.0)) }).unwrap();
    assert!(h.engine.actors.ignite(id, 240));
    assert!(h.engine.light_at(Vec2::new(60.0, 55.0)).luma() > dark + 0.2, "its fire lights round it");
    h.engine.actors.extinguish(id);
    assert!(close(h.engine.light_at(Vec2::new(60.0, 55.0)).luma(), dark));

    // The sun at noon, straight overhead: this room has a ceiling, so a hole is cut in it,
    // and the slab shades what is under it from the sun but not from the sky's ambient light.
    let t = h.engine.world.terrain.as_mut().unwrap();
    t.carve_circle(Vec2::new(120.0, 0.0), 12.0, |_| {});
    h.engine.weather.set_day(0.5, 0);
    let (open, shaded) = (Vec2::new(120.0, 20.0), Vec2::new(120.0, 50.0));
    let (open, shaded) = (h.engine.light_at(open), h.engine.light_at(shaded));
    let sun = h.engine.weather.day_look().unwrap().sun;
    assert!(sun.strength > 0.5);
    assert!((open.luma() - shaded.luma() - sun.color.luma() * sun.strength).abs() < 1e-3, "the sun's share: {open:?} against {shaded:?}");
    // The day tints the ambient light: at noon, white, so it is the game's colour.
    assert!(close(shaded.luma(), AMBIENT.luma()), "{shaded:?}");
}

/// A placed lamp that drifts right a pixel a tick.
#[derive(Clone)]
struct Drift {
    lamp: LightId,
}

impl Drift {
    fn init(ctx: &mut Ctx) -> Self {
        room(ctx, |_, _| false);
        Drift { lamp: ctx.lights.place(Light::point(Vec2::new(20.0, 40.0), 40.0)).unwrap() }
    }
}

impl Game for Drift {
    fn update(&mut self, ctx: &mut Ctx) {
        let pos = ctx.lights.get(self.lamp).unwrap().pos;
        ctx.lights.move_to(self.lamp, pos + Vec2::X);
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn a_rewind_reads_the_light_it_read_before() {
    let mut h = HeadlessGame::new(&config(), 1, Drift::init).unwrap();
    for _ in 0..10 {
        h.step();
    }
    let p = Vec2::new(50.0, 40.0);
    let saved = h.engine.snapshot();
    let then = h.engine.light_at(p);
    for _ in 0..20 {
        h.step();
    }
    assert_ne!(h.engine.light_at(p), then, "the lamp moved on");
    h.engine.restore(&saved).unwrap();
    assert_eq!(h.engine.light_at(p), then);
}

#[test]
fn one_reading_with_64_lights_in_reach_is_cheap() {
    let mut h = HeadlessGame::new(&config(), 1, Wall::init).unwrap();
    // 64 lights round a point in the open left half of the room, as many as a tile of the
    // light pass takes; each is 10 to 32.5 pixels away and reaches it, so each casts its
    // ray all the way. `RE_LIGHT_AT_NO_SHADOW` set measures the same without the rays.
    h.engine.lights.clear();
    let shadow = if std::env::var("RE_LIGHT_AT_NO_SHADOW").is_ok() { Shadow::None } else { Shadow::Soft(8.0) };
    let p = Vec2::new(40.0, 44.0);
    for i in 0..64 {
        let a = i as f32 * 0.4;
        let d = 10.0 + (i % 4) as f32 * 7.5;
        let at = (p + Vec2::from_angle(a) * d).clamp(Vec2::new(8.0, 10.0), Vec2::new(74.0, 78.0));
        h.engine.lights.place(Light::point(at, 60.0).shadow(shadow)).unwrap();
    }
    // A warm-up, then the middle of five batches of 1,000 calls.
    let mut sum = 0.0;
    let mut batch = |n: u32| {
        let start = std::time::Instant::now();
        for i in 0..n {
            sum += h.engine.light_at(p + Vec2::new((i % 3) as f32, 0.0)).luma();
        }
        start.elapsed().as_secs_f64() * 1e6 / n as f64
    };
    batch(500);
    let mut times: Vec<f64> = (0..5).map(|_| batch(1_000)).collect();
    times.sort_by(f64::total_cmp);
    let each = times[2];
    println!("light_at with 64 lights in reach: {each:.2} µs a call (batches {times:.2?}, sum {sum})");
    if !cfg!(debug_assertions) {
        assert!(each < 5.0, "{each} µs a call");
    }
}

/// A scripted watchman who reads the light where it stands and where it looks.
#[cfg(feature = "lua")]
const WATCHMAN: &str = "return {
    update = function(self)
        local here = world.light_at(self.pos - vec2(0, 8))
        self.vars.here = here:luma()
        self.vars.red = here.r
        self.vars.there = world.light_at(30, 40):luma()
    end,
}";

#[cfg(feature = "lua")]
#[derive(Clone)]
struct Watch {
    watchman: ActorId,
}

#[cfg(feature = "lua")]
impl Watch {
    fn init(ctx: &mut Ctx) -> Self {
        room(ctx, |_, _| false);
        ctx.lights.place(Light::point(Vec2::new(60.0, 60.0), 40.0).color(Color::linear(1.0, 0.5, 0.2))).unwrap();
        ctx.hot_reload.enabled = false;
        ctx.scripts.load_source("watchman", WATCHMAN).unwrap();
        let watchman = ctx.spawn_scripted("watchman", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(70.0, 68.0)) }).unwrap();
        Watch { watchman }
    }
}

impl Game for Watch {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[cfg(all(feature = "lua", feature = "debug-overlay"))]
#[test]
fn lua_reads_the_light_rust_reads() {
    use voidlith::engine::tuning::{VarValue, VarsView};
    let mut h = HeadlessGame::new(&config(), 1, Watch::init).unwrap();
    h.step();
    let mut view = VarsView::default();
    h.engine.scripts.inspect(h.engine.game.watchman, &mut view);
    let number = |name| match view.get(name) {
        Some(VarValue::Number(n)) => n as f32,
        other => panic!("{name}: {other:?}"),
    };
    let here = h.engine.light_at(Vec2::new(70.0, 60.0));
    assert!(here.luma() > 0.3);
    assert!((number("here") - here.luma()).abs() < 1e-5, "{} against {}", number("here"), here.luma());
    assert!((number("red") - here.r).abs() < 1e-5);
    assert!((number("there") - h.engine.light_at(Vec2::new(30.0, 40.0)).luma()).abs() < 1e-5);
    assert!(h.engine.scripts.take_errors().is_empty());
}
