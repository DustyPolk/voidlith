//! Weather and rewind (SPEC.md sections 15.2 and 15.5): the weather's
//! whole state is in an engine snapshot, so a rewind across a lightning strike replays to
//! the same state, tick for tick: the strike lands in the same place and burns, scorches
//! and charges the same pixels, its thunder comes when it did, the rain adds the same
//! water, and a script's `lightning` hook hears it again.
#![cfg(feature = "lua")]

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::weather::{Climate, Readings, WeatherEvent, WeatherState};

const ROCK: [u8; 4] = [100, 92, 84, 255];

/// A floor of rock with a stand of grass, a wooden hut and a pool, under a storm. The game
/// calls down a strike on the hut at tick 100 and on the pool at tick 140, besides the
/// storm's own, and notes every strike and thunder.
#[derive(Clone)]
struct Storm {
    strikes: Vec<(u64, Vec2, bool)>,
    thunder: Vec<u64>,
}

fn world(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 84..) => Some((ROCK, Material::Rock)),
        (20..70, 80..84) => Some(([70, 150, 50, 255], Material::Grass)),
        (100..140, 60..62) | (100..102 | 138..140, 62..84) => Some(([124, 86, 52, 255], Material::Wood)),
        (170..230, 76..84) => Some(([40, 110, 220, 255], Material::Water)),
        (168..170 | 230..232, 70..84) => Some((ROCK, Material::Rock)),
        _ => None,
    }
}

impl Storm {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(320, 96, Vec2::ZERO, 10).generate_materials(world);
        ctx.world.keep_edits(1 << 20);
        ctx.weather.set_climate(Climate::stormy());
        ctx.weather.force(WeatherState::Storm, 30);
        ctx.weather.hold(true);
        ctx.weather.set_focus(Vec2::new(160.0, 48.0));
        Storm { strikes: Vec::new(), thunder: Vec::new() }
    }
}

impl Game for Storm {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 100 {
            ctx.weather.strike(Vec2::new(120.0, 0.0));
        }
        if ctx.time.tick == 140 {
            ctx.weather.strike(Vec2::new(200.0, 0.0));
        }
        let tick = ctx.time.tick;
        for e in ctx.weather.events() {
            match *e {
                WeatherEvent::Lightning { pos, ground } => self.strikes.push((tick, pos, ground)),
                WeatherEvent::Thunder { .. } => self.thunder.push(tick),
                _ => {}
            }
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(160.0, 48.0));
    }
}

/// Counts the strikes it hears and keeps the last one's distance, in its vars.
const HEARER: &str = "return { lightning = function(self, pos, distance)
    self.vars.heard = (self.vars.heard or 0) + 1
    self.vars.last = distance
end }";

#[test]
fn a_rewind_of_120_ticks_across_a_lightning_strike_replays_to_the_same_state() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (320, 96), guard: 8, max_sprites: 256, max_particles: 8192, max_streaks: 4096, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Storm::init).unwrap();
    h.engine.hot_reload.enabled = false;
    h.engine.scripts.load_source("hearer", HEARER).unwrap();
    h.engine.ctx().spawn_scripted("hearer", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(150.0, 40.0)) }).unwrap();
    for _ in 0..60 {
        h.step();
    }
    // The snapshot holds the weather's whole state: readings, generators, thunder on its
    // way, the rain's water count.
    let saved = h.engine.snapshot();
    let (strikes_before, weather_before) = (h.engine.game.strikes.len(), h.engine.weather.readings());
    let mut hashes = Vec::new();
    for _ in 0..120 {
        h.step();
        hashes.push(h.engine.state_hash());
    }
    let strikes: Vec<_> = h.engine.game.strikes[strikes_before..].to_vec();
    let thunder = h.engine.game.thunder.clone();
    let ground = strikes.iter().filter(|s| s.2).count();
    assert!(strikes.iter().any(|s| s.0 == 100) && strikes.iter().any(|s| s.0 == 140), "both strikes called down: {strikes:?}");
    assert!(ground >= 2, "{strikes:?}");
    assert!(!thunder.is_empty(), "thunder came in the window");
    assert!(h.engine.weather.rain_water() > 0, "and rained water");

    assert_eq!(h.engine.restore(&saved), Ok(()));
    assert_eq!(h.engine.weather.readings(), weather_before);
    assert_eq!(h.engine.game.strikes.len(), strikes_before, "the game's own state went back too");
    for (i, &want) in hashes.iter().enumerate() {
        h.step();
        assert_eq!(h.engine.state_hash(), want, "tick {} after the rewind", i + 1);
    }
    assert_eq!(h.engine.game.strikes[strikes_before..], strikes[..], "the same strikes in the same places");
    assert_eq!(h.engine.game.thunder, thunder, "the same thunder at the same ticks");
    assert!(h.engine.scripts.take_errors().is_empty());
}

#[test]
fn restoring_puts_back_the_thunder_still_on_its_way() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (320, 96), guard: 8, max_sprites: 256, max_particles: 8192, max_streaks: 4096, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Storm::init).unwrap();
    // No storm of its own: only the strikes the game calls down at ticks 100 and 140,
    // whose thunder comes some ticks later by their distance from the focus.
    h.engine.weather.set(Readings { cover: 0.6, ..Default::default() });
    for _ in 0..101 {
        h.step();
    }
    assert!(h.engine.game.thunder.is_empty(), "struck, not yet heard");
    let saved = h.engine.snapshot();
    for _ in 0..60 {
        h.step();
    }
    let heard = h.engine.game.thunder.clone();
    assert_eq!(heard.len(), 2, "both thunders, after the snapshot: {heard:?}");
    assert_eq!(h.engine.restore(&saved), Ok(()));
    for _ in 0..60 {
        h.step();
    }
    assert_eq!(h.engine.game.thunder, heard, "the thunder on its way came again, at the same ticks");
}
