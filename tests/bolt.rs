//! The bolt and the flash (SPEC.md section 15.5): what a lightning strike
//! looks like, and the limit on flash pulses.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::Gi;
use voidlith::sim::weather::{Readings, WeatherSim};
use voidlith::world::weather_look::{MAX_PULSES_A_SECOND, PULSE_LEVEL};

const ROCK: [u8; 4] = [90, 80, 70, 255];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 256, max_particles: 4096, max_streaks: 4096, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

/// A night: lighting on, almost no ambient light, a dark sky, a floor of rock at `floor`,
/// a back wall.
fn night(h: &mut Headless, w: u32, hgt: u32, floor: u32) {
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.02, 0.02, 0.03);
    r.settings.sky_top = Color::hex(0x05060c);
    r.settings.sky_bottom = Color::hex(0x10141f);
    h.world.create_terrain(w, hgt, Vec2::ZERO, 10).generate_materials(|_, y| (y >= floor).then_some((ROCK, Material::Rock)));
    let t = h.world.terrain.as_mut().unwrap();
    t.back_dim = 1.0;
    t.generate_back(|_, _| Some([110, 116, 130]));
}

/// One tick: the weather's look, then a frame with one particle step.
fn tick(h: &mut Headless, r: &Readings, n: u64, camera: Vec2) {
    h.renderer.apply_weather(&mut h.world, Some(r), n);
    h.renderer.sim_steps = 1;
    let mut f = h.renderer.begin_frame();
    f.camera(camera);
    h.render();
}

fn still() -> Readings {
    Readings { cover: 0.0, storm: 1.0, ..Default::default() }
}

fn bolt_count(h: &Headless) -> usize {
    let kind = h.renderer.weather_look.bolt_kind;
    h.renderer.read_particles().iter().filter(|p| p.kind == kind).count()
}

#[test]
fn a_strike_never_uses_more_than_1024_particles_and_every_frame_of_it_is_saved() {
    // A tall view, so the bolt is long: from the top of the view, 8 above the screen, down
    // to a floor near its bottom.
    let mut h = renderer(320, 180);
    night(&mut h, 320, 180, 176);
    let camera = Vec2::new(160.0, 90.0);
    tick(&mut h, &still(), 0, camera);
    let hit = WeatherSim::new(1).ground_strike(&mut h.world, Vec2::new(160.0, 0.0)).unwrap();
    h.renderer.lightning(hit, true, 1);
    std::fs::create_dir_all("target/shots/41b").unwrap();
    let mut most = 0;
    for n in 1..=16 {
        tick(&mut h, &still(), n, camera);
        let used = bolt_count(&h);
        most = most.max(used);
        assert!(used <= 1024, "tick {n}: {used} particles");
        let path = format!("target/shots/41b/strike_{n:02}.png");
        h.save_final(&path).unwrap();
        assert!(std::path::Path::new(&path).exists());
    }
    assert!(most > 300, "the bolt is drawn, twice over at once: at most {most} particles");
    assert_eq!(bolt_count(&h), 0, "and gone at the end");
}

/// The brightness of the back wall at a column, the mean over a band of rows above the floor.
fn wall(h: &Headless, x: u32) -> f32 {
    let (w, _, px) = h.renderer.read_final();
    (120..150).map(|y| ((y * w + x) * 4) as usize).map(|i| px[i] as f32 + px[i + 1] as f32 + px[i + 2] as f32).sum::<f32>() / 30.0
}

/// With global illumination on, the light of a bolt striking at x 45, on the back wall left
/// and right of x 100, with or without a pillar there; at the frame `at` after the strike.
fn lit_by_bolt(pillar: bool, at: u64) -> (f32, f32) {
    let mut h = renderer(200, 180);
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.0, 0.0, 0.0);
    r.settings.sky_top = Color::BLACK;
    r.settings.sky_bottom = Color::BLACK;
    r.settings.gi = Gi::radiance_cascades();
    h.world.create_terrain(200, 180, Vec2::ZERO, 10).generate_materials(|x, y| (y >= 160 || (pillar && (98..104).contains(&x) && y >= 90)).then_some((ROCK, Material::Rock)));
    let t = h.world.terrain.as_mut().unwrap();
    t.back_dim = 1.0;
    t.generate_back(|_, _| Some([150, 150, 150]));
    let camera = Vec2::new(100.0, 90.0);
    let draw = |h: &mut Headless| {
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(camera);
        h.render();
    };
    draw(&mut h);
    // 53 pixels from the pillar, out of its reach: the strike lands on the floor.
    let hit = WeatherSim::new(1).ground_strike(&mut h.world, Vec2::new(45.0, 0.0)).unwrap();
    assert!((hit.x - 45.5).abs() < 1.0, "{hit}");
    // The bolt alone: no flash of the ambient light, no point light, only its glow.
    h.renderer.lightning(hit, true, 1);
    for _ in 0..at {
        draw(&mut h);
    }
    (wall(&h, 88), wall(&h, 116))
}

#[test]
fn with_global_illumination_a_pillar_beside_the_bolt_casts_a_shadow_away_from_it() {
    let (near, far) = lit_by_bolt(true, 4);
    let (open_near, open_far) = lit_by_bolt(false, 4);
    assert!(open_near > 30.0, "the bolt lights the wall: {open_near}");
    // Without the pillar the far side is a little dimmer, being further; with it, much
    // dimmer: the pillar's shadow falls away from the bolt.
    let (with, without) = (far / near, open_far / open_near);
    assert!(with < without * 0.6, "far over near: {with:.2} with the pillar, {without:.2} without ({near:.0}, {far:.0}; {open_near:.0}, {open_far:.0})");
}

/// The mean brightness of the final image in linear light, 0 to 1: how much light the eye
/// gets, not how bright the encoded bytes are.
fn brightness(h: &Headless) -> f32 {
    let (_, _, px) = h.renderer.read_final();
    let linear = |b: u8| {
        let c = b as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    px.chunks_exact(4).map(|p| 0.2126 * linear(p[0]) + 0.7152 * linear(p[1]) + 0.0722 * linear(p[2])).sum::<f32>() / (px.len() / 4) as f32
}

/// The flash levels and the brightest frame over a strike, with or without reduce_flashes,
/// and the brightness before it.
fn flash(reduce: bool) -> (f32, f32, f32) {
    let mut h = renderer(160, 90);
    night(&mut h, 160, 90, 80);
    h.renderer.settings.reduce_flashes = reduce;
    let camera = Vec2::new(80.0, 45.0);
    tick(&mut h, &still(), 0, camera);
    let dark = brightness(&h);
    let hit = WeatherSim::new(1).ground_strike(&mut h.world, Vec2::new(80.0, 0.0)).unwrap();
    h.renderer.lightning(hit, true, 1);
    let (mut level, mut bright) = (0.0f32, 0.0f32);
    for n in 1..=16 {
        tick(&mut h, &still(), n, camera);
        level = level.max(h.renderer.flash_level(n));
        bright = bright.max(brightness(&h));
    }
    (level, bright, dark)
}

#[test]
fn with_reduce_flashes_the_peak_brightness_is_below_half() {
    let (level, bright, dark) = flash(false);
    let (soft, soft_bright, soft_dark) = flash(true);
    assert_eq!(level, 1.0);
    eprintln!("flash: level {level} to {soft}; frame {dark:.3} to {bright:.3}, reduced {soft_dark:.3} to {soft_bright:.3}");
    assert!(soft < level / 2.0, "flash level {soft} against {level}");
    assert!(bright - dark > 0.08, "a full flash lights the scene: {dark:.3} to {bright:.3}");
    assert!(soft_bright - soft_dark < (bright - dark) / 2.0, "the frame brightens by {:.3} reduced against {:.3}", soft_bright - soft_dark, bright - dark);
}

/// A game in a storm that calls lightning down every tick, and records the flash.
#[derive(Clone)]
struct Barrage {
    levels: Vec<f32>,
}

impl Barrage {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(320, 120, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 100).then_some((ROCK, Material::Rock)));
        ctx.weather.set(Readings { cover: 1.0, rain: 1.0, storm: 1.0, ..Default::default() });
        Barrage { levels: Vec::new() }
    }
}

impl Game for Barrage {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        ctx.weather.strike(Vec2::new(40.0 + (tick % 7) as f32 * 37.0, 0.0));
        self.levels.push(ctx.gfx.flash_level(tick));
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(160.0, 60.0));
    }
}

#[test]
fn a_storm_striking_as_often_as_it_can_flashes_at_most_three_pulses_a_second() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 8192, max_streaks: 4096, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Barrage::init).unwrap();
    for _ in 0..600 {
        h.step();
    }
    let levels = &h.engine.game.levels;
    // A pulse is a rise of the brightness through the threshold.
    let starts: Vec<usize> = (1..levels.len()).filter(|&i| levels[i] >= PULSE_LEVEL && levels[i - 1] < PULSE_LEVEL).collect();
    // Fewer show than are counted: a flash that starts while another is bright adds no rise.
    assert!(starts.len() >= 8, "it flashes: {} pulses in ten seconds", starts.len());
    let worst = (0..levels.len()).map(|w| starts.iter().filter(|&&s| s >= w && s < w + 60).count()).max().unwrap();
    assert!(worst <= MAX_PULSES_A_SECOND, "{worst} pulses in one second");
    // And between pulses the flash keeps showing, faintly: no strike is lost.
    assert!(levels.iter().filter(|&&l| l > 0.0).count() > 500, "the sky keeps flickering");
}
