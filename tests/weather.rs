//! The weather driver (SPEC.md section 15.5).

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::Rewind;
use voidlith::sim::weather::{Climate, GUST_LENGTH, GUST_SPEED, Readings, WeatherEvent, WeatherSim, WeatherState, wind_at};

const RATE: u32 = 60;

fn running(seed: u64, climate: Climate) -> WeatherSim {
    let mut w = WeatherSim::new(seed);
    w.set_climate(climate);
    w
}

#[test]
fn the_same_seed_gives_the_same_readings_for_100_000_ticks_and_another_seed_does_not() {
    let (mut a, mut b, mut c) = (running(7, Climate::temperate()), running(7, Climate::temperate()), running(8, Climate::temperate()));
    let mut differs = false;
    let mut states = [0u32; 4];
    for tick in 0..100_000 {
        a.step(RATE);
        b.step(RATE);
        c.step(RATE);
        assert_eq!((a.readings(), a.state(), a.events()), (b.readings(), b.state(), b.events()), "at tick {tick}");
        differs |= a.readings() != c.readings();
        states[a.state() as usize] += 1;
    }
    assert!(differs, "another seed gives other weather");
    // In 28 minutes of temperate weather it was clear, cloudy and rainy (a storm there is
    // rare: it follows rain three times in ten, and cloud once in twenty).
    assert!(states[..3].iter().all(|&n| n > 0), "ticks in each state: {states:?}");
}

#[test]
fn rain_never_exceeds_what_cover_allows_nor_storm_what_rain_allows() {
    let mut w = running(3, Climate::stormy());
    let (mut wettest, mut stormiest) = (0.0f32, 0.0f32);
    for tick in 0..100_000 {
        w.step(RATE);
        let r = w.readings();
        let rain_cap = ((r.cover - 0.5) / 0.3).clamp(0.0, 1.0);
        let storm_cap = ((r.rain - 0.5) / 0.3).clamp(0.0, 1.0);
        assert!(r.rain <= rain_cap + 1e-6, "tick {tick}: rain {} with cover {}", r.rain, r.cover);
        assert!(r.storm <= storm_cap + 1e-6, "tick {tick}: storm {} with rain {}", r.storm, r.rain);
        assert!((0.0..=1.0).contains(&r.wetness));
        (wettest, stormiest) = (wettest.max(r.rain), stormiest.max(r.storm));
    }
    assert!(wettest > 0.9 && stormiest > 0.8, "the stormy climate rains hard and storms: rain {wettest}, storm {stormiest}");
}

#[test]
fn force_goes_to_a_state_now_and_blends_the_readings_there() {
    let mut w = running(5, Climate::temperate());
    for _ in 0..600 {
        w.step(RATE);
    }
    assert_eq!(w.state(), WeatherState::Clear);
    w.force(WeatherState::Storm, 120);
    assert_eq!(w.state(), WeatherState::Storm);
    assert!(w.events().contains(&WeatherEvent::StateChanged { from: WeatherState::Clear, to: WeatherState::Storm }));
    let mut events = Vec::new();
    for _ in 0..120 {
        w.step(RATE);
        events.extend_from_slice(w.events());
    }
    let r = w.readings();
    assert!(r.cover > 0.9 && r.rain > 0.8 && r.storm > 0.6 && r.wind.x > 1.4, "storm readings after the blend: {r:?}");
    assert!(events.contains(&WeatherEvent::RainStarted));
}

#[test]
fn hold_stops_state_changes_but_not_the_wobble() {
    let mut w = running(9, Climate::temperate());
    w.force(WeatherState::Cloudy, 1);
    w.hold(true);
    let (mut lowest, mut highest) = (1.0f32, 0.0f32);
    for _ in 0..50_000 {
        w.step(RATE);
        assert_eq!(w.state(), WeatherState::Cloudy);
        (lowest, highest) = (lowest.min(w.readings().cover), highest.max(w.readings().cover));
    }
    assert!(highest - lowest > 0.02, "the cover still wobbles: {lowest} to {highest}");
    w.hold(false);
    let changed = (0..50_000).any(|_| {
        w.step(RATE);
        w.state() != WeatherState::Cloudy
    });
    assert!(changed, "let go, it changes again");
}

#[test]
fn set_fixes_the_readings_until_force_or_set_climate() {
    let mut w = WeatherSim::new(1);
    let fixed = Readings { cover: 0.85, rain: 0.4, wind: Vec2::new(-0.7, 0.0), gust: 0.3, storm: 0.0, wetness: 0.5, cold: 0.0 };
    w.set(fixed);
    assert!(w.is_on());
    for _ in 0..20_000 {
        w.step(RATE);
        assert_eq!(w.readings(), fixed);
    }
    w.set_climate(Climate::dry());
    for _ in 0..600 {
        w.step(RATE);
    }
    assert_ne!(w.readings(), fixed, "a climate lets the readings go again");
}

#[test]
fn advance_is_the_same_as_that_many_ticks() {
    let (mut a, mut b) = (running(11, Climate::stormy()), running(11, Climate::stormy()));
    a.advance(30_000, RATE);
    for _ in 0..30_000 {
        b.step(RATE);
    }
    assert_eq!((a.readings(), a.state()), (b.readings(), b.state()));
    assert!(a.events().is_empty(), "advance keeps no events");
}

#[test]
fn off_raises_nothing_and_reads_zero() {
    let mut w = WeatherSim::new(4);
    for _ in 0..100_000 {
        w.step(RATE);
        assert!(w.events().is_empty());
    }
    assert_eq!(w.readings(), Readings::default());
    w.set_climate(Climate::stormy());
    w.force(WeatherState::Storm, 10);
    w.advance(1000, RATE);
    w.off();
    assert!(!w.is_on());
    w.step(RATE);
    assert_eq!((w.readings(), w.events().len()), (Readings::default(), 0));
}

#[test]
fn rain_starts_and_stops_and_a_storm_strikes_with_thunder_after() {
    let mut w = running(2, Climate::stormy());
    w.set_focus(Vec2::new(500.0, 0.0));
    let (mut started, mut stopped, mut strikes, mut thunder) = (0, 0, Vec::new(), Vec::new());
    for tick in 0..100_000u64 {
        w.step(RATE);
        for e in w.events() {
            match *e {
                WeatherEvent::RainStarted => started += 1,
                WeatherEvent::RainStopped => stopped += 1,
                WeatherEvent::Lightning { pos, .. } => {
                    assert!((pos.x - 500.0).abs() <= 160.0, "round the focus: {pos}");
                    strikes.push(tick);
                }
                WeatherEvent::Thunder { loudness, .. } => {
                    assert!((0.5..=1.0).contains(&loudness));
                    thunder.push(tick);
                }
                _ => {}
            }
        }
    }
    assert!(started > 0 && (started - stopped) <= 1, "rain started {started} times and stopped {stopped}");
    assert!(strikes.len() > 20 && thunder.len() + 8 >= strikes.len(), "{} strikes, {} thunders", strikes.len(), thunder.len());
    assert!(thunder[0] > strikes[0], "thunder after the lightning");
    // A strike the game asks for seeks the ground; with no engine to land it, it stays where
    // it was asked for.
    w.strike(Vec2::new(10.0, 20.0));
    assert!(w.events().contains(&WeatherEvent::Lightning { pos: Vec2::new(10.0, 20.0), ground: true }));
}

/// A game that sets a temperate climate, then a stormy one at tick 100.
#[derive(Clone)]
struct Sky;

impl Sky {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.weather.set_climate(Climate::temperate());
        Sky
    }
}

impl Game for Sky {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 100 {
            ctx.weather.set_climate(Climate::stormy());
            ctx.weather.force(WeatherState::Rain, 60);
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn a_rewind_across_set_climate_replays_to_the_same_readings() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Sky::init).unwrap();
    let mut ring = Rewind::new(400);
    let mut seen = Vec::new();
    for _ in 0..300 {
        h.engine.record(&mut ring);
        seen.push((h.engine.state_hash(), h.engine.weather.readings(), h.engine.weather.climate().states[3].min_ticks));
        h.step();
    }
    assert_eq!(h.engine.weather.state(), WeatherState::Rain);
    assert_eq!(h.engine.rewind(&mut ring, 50), Ok(50));
    assert_eq!(h.engine.weather.climate(), &Climate::temperate(), "the climate table came back too");
    assert_eq!((h.engine.state_hash(), h.engine.weather.readings()), (seen[50].0, seen[50].1));
    for (i, expected) in seen.iter().enumerate().skip(51) {
        h.step();
        assert_eq!((h.engine.state_hash(), h.engine.weather.readings(), h.engine.weather.climate().states[3].min_ticks), *expected, "at tick {i}");
    }
}

#[test]
fn a_tick_of_clear_weather_costs_at_most_a_microsecond() {
    let mut w = running(6, Climate::temperate());
    w.advance(100, RATE);
    assert_eq!(w.state(), WeatherState::Clear);
    let t0 = std::time::Instant::now();
    for _ in 0..100_000 {
        w.step(RATE);
        std::hint::black_box(w.readings());
    }
    let each = t0.elapsed().as_secs_f64() * 1e6 / 100_000.0;
    // Debug builds are slower; the release build measures in SPEC 19.5.
    assert!(each < if cfg!(debug_assertions) { 20.0 } else { 1.0 }, "{each} us a tick");
}

#[test]
fn advance_keeps_the_events_the_tick_had() {
    let mut w = running(12, Climate::stormy());
    w.step(RATE);
    w.strike(Vec2::new(40.0, 0.0));
    let before = w.events().to_vec();
    w.advance(5_000, RATE);
    assert_eq!(w.events(), &before[..], "the tick's own events outlive a fast forward");
    // They land as any other would.
    w.land_strikes(|at| Some(at + Vec2::new(0.0, 90.0)));
    assert!(w.events().iter().any(|e| matches!(e, WeatherEvent::Lightning { ground: true, pos } if pos.y == 90.0)));
    w.step(RATE);
    assert!(!w.events().iter().any(|e| matches!(e, WeatherEvent::Lightning { pos, .. } if pos.y == 90.0)), "and are gone the tick after");
}

#[test]
fn hold_on_keeps_readings_fixed_by_set_and_hold_off_lets_them_go() {
    let mut w = running(5, Climate::stormy());
    let fixed = Readings { cover: 0.2, rain: 0.0, wind: Vec2::new(0.3, 0.0), gust: 0.1, storm: 0.0, wetness: 0.0, cold: 0.0 };
    w.set(fixed);
    w.hold(true);
    for _ in 0..600 {
        w.step(RATE);
        assert_eq!(w.readings(), fixed, "holding keeps what set fixed");
    }
    w.hold(false);
    for _ in 0..600 {
        w.step(RATE);
    }
    assert_ne!(w.readings(), fixed, "let go, the readings move again");
}

#[test]
fn gusts_move_on_every_tick_however_long_the_session() {
    let mut w = running(5, Climate::stormy());
    let r = Readings { cover: 0.2, rain: 0.0, wind: Vec2::new(1.0, 0.0), gust: 0.5, storm: 0.0, wetness: 0.0, cold: 0.0 };
    w.set(r);
    // Ticks below 2^24 give what they always gave, so recorded sessions replay the same.
    for tick in [0, 1, 999, 1_234_567, (1 << 24) - 1] {
        assert_eq!(w.wind_at(37.0, tick), wind_at(37.0, tick as f32, r.wind, r.gust, GUST_LENGTH, GUST_SPEED), "tick {tick}");
    }
    // Past 2^24 ticks (78 hours at 60 a second) a tick is no longer exact as an f32.
    for tick in (1u64 << 24)..(1 << 24) + 200 {
        assert_ne!(w.wind_at(37.0, tick), w.wind_at(37.0, tick + 1), "the gusts stood still from tick {tick} to the next");
    }
    let years = 60 * 60 * 24 * 365 * 3;
    assert_ne!(w.wind_at(37.0, years), w.wind_at(37.0, years + 1), "and still move after three years");
}
