//! Impact frames and visible thunder (SPEC.md section 15.5).

use std::collections::HashSet;

use voidlith::sim::fx::Effect;
use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::sim::weather::{Readings, WeatherEvent, WeatherSim};

const PALETTE: [u32; 10] = [0x0b0d1a, 0x2d3350, 0x4a5a8c, 0x6d7a99, 0xcdd6e3, 0x5c3a22, 0xb0834a, 0x2f7336, 0xf07b23, 0x8fb8ff];

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 4096, max_streaks: 4096, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let r = &mut h.renderer;
    r.set_palette(Some(Palette::from_hex(&PALETTE)));
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.15, 0.15, 0.2);
    r.settings.sky_top = Color::hex(0x2d3350);
    r.settings.sky_bottom = Color::hex(0x4a5a8c);
    // Hills of earth and grass with an orange lamp-lit glow, so that a plain frame uses many colours.
    h.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(|x, y| {
        let ground = 62 + ((x as f32 * 0.1).sin() * 6.0) as u32;
        (y >= ground).then_some((if y < ground + 3 { [0x2f, 0x73, 0x36, 255] } else { [0x5c, 0x3a, 0x22, 255] }, Material::Rock))
    });
    h
}

fn tick(h: &mut Headless, n: u64) {
    h.renderer.apply_weather(&mut h.world, Some(&Readings { cover: 0.0, storm: 1.0, ..Default::default() }), n);
    h.renderer.sim_steps = 1;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(80.0, 45.0));
    f.light(Light::point(Vec2::new(40.0, 50.0), 40.0).color(Color::hex(0xf07b23)).intensity(1.5));
    h.render();
}

fn colours(h: &Headless) -> HashSet<[u8; 3]> {
    let (_, _, px) = h.renderer.read_final();
    px.chunks_exact(4).map(|p| [p[0], p[1], p[2]]).collect()
}

/// The colours of each frame of a strike, and whether it was an impact frame.
fn strike(reduce: bool, hold: f32) -> Vec<(bool, HashSet<[u8; 3]>)> {
    let mut h = renderer();
    h.renderer.settings.reduce_flashes = reduce;
    h.renderer.settings.dither_hold = hold;
    tick(&mut h, 0);
    let hit = WeatherSim::new(1).ground_strike(&mut h.world, Vec2::new(100.0, 0.0)).unwrap();
    h.renderer.lightning(hit, true, 1);
    let mut frames = Vec::new();
    std::fs::create_dir_all("target/shots/41c").unwrap();
    for n in 1..=6 {
        tick(&mut h, n);
        if !reduce && hold == 0.0 {
            h.save_final(format!("target/shots/41c/strike_{n:02}.png")).unwrap();
        }
        frames.push((h.renderer.impact_frame(), colours(&h)));
    }
    frames
}

#[test]
fn the_impact_frame_holds_only_the_four_flash_colours() {
    let flash: HashSet<[u8; 3]> = Palette::from_hex(&PALETTE).flash_colours(None).iter().map(|&i| Color::hex(PALETTE[i as usize]).to_rgb8()).collect();
    assert_eq!(flash.len(), 4, "four different colours: {flash:?}");
    for hold in [0.0, 0.05] {
        let frames = strike(false, hold);
        let impacts: Vec<usize> = frames.iter().enumerate().filter(|(_, f)| f.0).map(|(i, _)| i + 1).collect();
        assert_eq!(impacts, vec![1, 2], "the two ticks of the first peak, with dither hold {hold}");
        for (i, (impact, seen)) in frames.iter().enumerate() {
            if *impact {
                assert!(seen.is_subset(&flash), "frame {}: {} colours, {:?} not flash colours", i + 1, seen.len(), seen.difference(&flash).collect::<Vec<_>>());
            }
        }
        // The frames after it are drawn in the whole palette again.
        assert!(frames[4].1.len() > 4, "after the impact: {} colours", frames[4].1.len());
    }
}

#[test]
fn with_reduce_flashes_no_impact_frame_is_drawn() {
    let frames = strike(true, 0.0);
    assert!(frames.iter().all(|f| !f.0), "no impact frame");
    assert!(frames.iter().all(|f| f.1.len() > 4), "every frame in the whole palette");
    // Nor when the look turns them off.
    let mut h = renderer();
    h.renderer.weather_look.impact_frames = false;
    tick(&mut h, 0);
    h.renderer.lightning(Vec2::new(100.5, 60.0), true, 1);
    tick(&mut h, 1);
    assert!(!h.renderer.impact_frame());
}

/// A game that calls a strike down at tick 10 and records when its thunder arrives.
#[derive(Clone)]
struct Thunderclap {
    thunder: Option<(u64, Vec2, f32)>,
}

impl Thunderclap {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(320, 120, Vec2::ZERO, 10).generate(|x, y| (y >= 100 || (x / 8) % 2 == 0 && y >= 60).then_some(if (x / 8) % 2 == 0 { [0xcd, 0xd6, 0xe3, 255] } else { [0x5c, 0x3a, 0x22, 255] }));
        ctx.weather.set(Readings { cover: 0.5, ..Default::default() });
        Thunderclap { thunder: None }
    }
}

impl Game for Thunderclap {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 10 {
            ctx.weather.strike(Vec2::new(300.0, 0.0));
        }
        for e in ctx.weather.events() {
            if let WeatherEvent::Thunder { loudness, pos, .. } = *e {
                self.thunder = Some((ctx.time.tick, pos, loudness));
            }
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(160.0, 60.0));
    }
}

#[test]
fn the_thunder_ring_appears_at_the_tick_the_delay_gives() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 4096, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Thunderclap::init).unwrap();
    let rings = |h: &HeadlessGame<Thunderclap>| h.engine.fx.effects().filter(|e| matches!(e, Effect::Shockwave(_))).count();
    let mut ring_at = None;
    std::fs::create_dir_all("target/shots/41c").unwrap();
    for _ in 0..200 {
        h.step();
        let tick = h.engine.time.tick - 1;
        if ring_at.is_none() && rings(&h) > 0 {
            ring_at = Some(tick);
        }
        if ring_at.is_some_and(|t| tick == t + 12) {
            h.save_final("target/shots/41c/thunder_ring.png").unwrap();
        }
    }
    let (heard, pos, loudness) = h.engine.game.thunder.expect("the thunder arrived");
    assert!((30..=130).contains(&heard), "20 to 120 ticks after the strike at 10: {heard}");
    assert_eq!(ring_at, Some(heard), "the ring starts in the tick the thunder arrives");
    assert!(pos.x > 250.0 && (0.5..=1.0).contains(&loudness), "from where the strike fell: {pos}, {loudness}");
}

#[test]
fn flash_colours_whose_indices_spell_a_nan_or_a_subnormal_float_are_drawn_as_named() {
    // Indices 4, 9, 3, 0 packed into a word are the bits of a subnormal float, and 0x10, 0xf0, 0x90, 0x7f those of a signalling NaN; a graphics card may flush the one to zero and quiet the other.
    let grey: Vec<u32> = (0..256).map(|i| i * 0x010101).collect();
    for (palette, picks) in [(PALETTE.to_vec(), [4usize, 9, 3, 0]), (grey, [0x10, 0xf0, 0x90, 0x7f])] {
        let mut h = renderer();
        h.renderer.set_palette(Some(Palette::from_hex(&palette)));
        h.renderer.weather_look.impact_colours = Some(picks.map(|i| Color::hex(palette[i])));
        tick(&mut h, 0);
        let hit = WeatherSim::new(1).ground_strike(&mut h.world, Vec2::new(100.0, 0.0)).unwrap();
        h.renderer.lightning(hit, true, 1);
        tick(&mut h, 1);
        assert!(h.renderer.impact_frame());
        let flash: HashSet<[u8; 3]> = picks.iter().map(|&i| Color::hex(palette[i]).to_rgb8()).collect();
        let seen = colours(&h);
        assert!(seen.is_subset(&flash) && seen.len() > 1, "indices {picks:?}: drew {seen:?}, named {flash:?}");
    }
}
