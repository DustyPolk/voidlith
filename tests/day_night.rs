//! Day and night (SPEC.md section 15.5): a clock in the weather driver
//! whose sun and moon are directional lights and whose sky tint follows the time of day;
//! deterministic, in snapshots, and read by scripts.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::sim::weather::{Readings, day_look};

const W: u32 = 160;
const H: u32 = 96;

/// Hills and a post on a floor, before a pale back wall.
#[derive(Clone, Default)]
struct Valley;

impl Valley {
    fn init(ctx: &mut Ctx) -> Self {
        let s = &mut ctx.gfx.settings;
        s.lighting = true;
        s.ambient = Color::linear(0.25, 0.25, 0.3);
        s.sky_top = Color::hex(0x5f8fd0);
        s.sky_bottom = Color::hex(0xa9c6e6);
        let t = ctx.world.create_terrain(W + 16, H + 16, Vec2::new(-8.0, -8.0), 10);
        t.generate_materials(|x, y| {
            let (x, y) = (x as i32 - 8, y as i32 - 8);
            let rock = y >= 80 || ((76..82).contains(&x) && y >= 46) || ((y - 80) * (y - 80) + (x - 20) * (x - 20) < 150) || ((y - 80) * (y - 80) + (x - 140) * (x - 140) < 150);
            rock.then_some(([110, 100, 90, 255], Material::Rock))
        });
        ctx.world.terrain.as_mut().unwrap().generate_back(|_, y| (y >= 30).then_some([170, 165, 160]));
        Valley
    }
}

impl Game for Valley {
    fn update(&mut self, ctx: &mut Ctx) {
        ctx.weather.set_focus(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
}

fn game() -> HeadlessGame<Valley> {
    let mut cfg = Config::new("day and night");
    cfg.gfx = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 256, max_particles: 4096, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Valley::init).unwrap();
    // Clear weather, held, so that only the clock changes the light.
    h.engine.weather.set(Readings::default());
    h
}

/// The scene at a time of day, the clock standing still, and its light buffer.
fn at(time: f32) -> (HeadlessGame<Valley>, (u32, u32, Vec<u8>)) {
    let mut h = game();
    h.engine.weather.set_day(time, 0);
    h.step();
    h.step();
    h.render();
    let light = h.engine.renderer.read_buffer(BufferView::Light);
    (h, light)
}

fn light_at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> u32 {
    let i = ((y * img.0 + x) * 4) as usize;
    img.2[i] as u32 + img.2[i + 1] as u32 + img.2[i + 2] as u32
}

#[test]
fn one_scene_at_dawn_noon_dusk_and_night() {
    std::fs::create_dir_all("target/shots/58c").unwrap();
    let mut open = Vec::new();
    for (name, time) in [("dawn", 0.27), ("noon", 0.5), ("dusk", 0.73), ("night", 0.0)] {
        let (h, light) = at(time);
        h.save_final(format!("target/shots/58c/{name}.png")).unwrap();
        open.push((name, light_at(&light, 60, 40), light));
    }
    let [dawn, noon, dusk, night] = [&open[0], &open[1], &open[2], &open[3]];
    assert!(noon.1 > dawn.1 && dawn.1 > night.1 && noon.1 > dusk.1, "brightest at noon, darkest at night: {:?}", open.iter().map(|o| (o.0, o.1)).collect::<Vec<_>>());
    // The low sun throws the post's shadow away from it: to the right at dawn, to the left
    // at dusk. The post stands at x 76..82 from y 46.
    let (right, left) = ((100, 74), (58, 74));
    assert!(light_at(&dawn.2, right.0, right.1) < light_at(&dawn.2, left.0, left.1), "at dawn the shadow falls right");
    assert!(light_at(&dusk.2, left.0, left.1) < light_at(&dusk.2, right.0, right.1), "at dusk the shadow falls left");
    // The sky takes the tint via effective_sky, while Settings::sky_top stays untinted.
    let sky = |time: f32| {
        let (h, _) = at(time);
        assert_eq!(h.engine.renderer.settings.sky_top, Color::hex(0x5f8fd0));
        h.engine.renderer.effective_sky()[1]
    };
    let (warm, day, dark) = (sky(0.27), sky(0.5), sky(0.0));
    assert!(warm.r / warm.b > day.r / day.b * 1.5, "{warm:?} at dawn, {day:?} at noon");
    assert!(dark.b > dark.r && dark.b < day.b * 0.5, "{dark:?} at night");
}

#[test]
fn the_clock_runs_and_comes_back_round_in_a_day() {
    let mut h = game();
    h.engine.weather.set_day(0.25, 600);
    for _ in 0..150 {
        h.step();
    }
    let t = h.engine.weather.time_of_day().unwrap();
    assert!((t - 0.5).abs() < 0.002, "a quarter of a 600-tick day on: {t}");
    for _ in 0..450 {
        h.step();
    }
    let t = h.engine.weather.time_of_day().unwrap();
    assert!((t - 0.25).abs() < 0.002 || (t - 1.25).abs() < 0.002, "round to where it began: {t}");
    h.engine.weather.day_off();
    assert_eq!(h.engine.weather.time_of_day(), None);
    assert_eq!(h.engine.weather.day_look(), None);
}

#[test]
fn the_clock_is_in_a_snapshot_and_comes_back_on_restore() {
    let mut h = game();
    h.engine.weather.set_day(0.1, 900);
    for _ in 0..60 {
        h.step();
    }
    let (snap, hash, then) = (h.engine.snapshot(), h.engine.state_hash(), h.engine.weather.time_of_day());
    for _ in 0..300 {
        h.step();
    }
    assert_ne!(h.engine.weather.time_of_day(), then);
    h.engine.restore(&snap).unwrap();
    assert_eq!(h.engine.weather.time_of_day(), then);
    assert_eq!(h.engine.state_hash(), hash);
    // And it is in the hash: the same weather at another time of day hashes otherwise.
    h.engine.weather.set_day(0.6, 900);
    assert_ne!(h.engine.state_hash(), hash);
}

#[test]
fn the_sun_and_moon_follow_the_time_and_clouds_dim_them() {
    let noon = day_look(0.5, 0.0);
    assert!(noon.sun.strength > 0.99 && noon.moon.strength == 0.0 && noon.sun.dir.y > 0.99, "{noon:?}");
    let midnight = day_look(0.0, 0.0);
    assert!(midnight.sun.strength == 0.0 && midnight.moon.strength > 0.25 && midnight.moon.dir.y > 0.99);
    // Sunrise from the left, sunset from the right, both low and warm.
    let (rise, set) = (day_look(0.27, 0.0), day_look(0.73, 0.0));
    assert!(rise.sun.dir.x > 0.9 && set.sun.dir.x < -0.9 && rise.sun.color.b < 0.6);
    // Overcast: a quarter of the sun.
    assert!((day_look(0.5, 1.0).sun.strength - 0.25).abs() < 0.01);
}

#[cfg(feature = "lua")]
#[test]
fn scripts_read_the_time_of_day() {
    let mut h = game();
    h.engine.hot_reload.enabled = false;
    let src = "return {
        update = function(self)
            if weather.time_of_day == nil then self.health = -1 else self.health = weather.time_of_day end
        end,
    }";
    h.engine.scripts.load_source("watcher", src).unwrap();
    let a = h.engine.ctx().spawn_scripted("watcher", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(10.0, 10.0)) }).unwrap();
    h.step();
    assert_eq!(h.engine.actors.get(a).unwrap().health, -1.0, "no clock: nil");
    h.engine.weather.set_day(0.75, 0);
    h.step();
    assert!(h.engine.scripts.take_errors().is_empty());
    assert_eq!(h.engine.actors.get(a).unwrap().health, 0.75);
}
