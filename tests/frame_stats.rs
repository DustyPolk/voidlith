//! Frame timing percentiles (SPEC.md section 18): one slow frame shows in p99 and max, which
//! a smoothed average hides.

use voidlith::engine::TimeRing;
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;

#[test]
fn percentiles_are_ranks_of_the_samples_held() {
    let mut ring = TimeRing::default();
    assert_eq!(ring.spread().max, 0.0, "an empty ring reports zeros");
    for ms in 1..=100 {
        ring.push(ms as f32);
    }
    let s = ring.spread();
    assert_eq!((s.p50, s.p99, s.max), (50.0, 99.0, 100.0));
}

#[test]
fn the_ring_keeps_only_the_latest_frames() {
    let mut ring = TimeRing::default();
    ring.push(500.0);
    for _ in 0..voidlith::engine::TIMED_FRAMES {
        ring.push(1.0);
    }
    assert_eq!(ring.len(), voidlith::engine::TIMED_FRAMES);
    assert_eq!(ring.spread().max, 1.0, "the old spike has left the ring");
}

#[derive(Clone)]
struct Hitch {
    ticks: u32,
}

impl Hitch {
    fn init(_: &mut Ctx) -> Self {
        Hitch { ticks: 0 }
    }
}

impl Game for Hitch {
    fn update(&mut self, _: &mut Ctx) {
        self.ticks += 1;
        if self.ticks % 60 == 30 {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn slow_ticks_show_in_max_and_p99_but_not_p50() {
    let mut h = HeadlessGame::new(&Config::new("hitch"), 1, Hitch::init).unwrap();
    for _ in 0..120 {
        h.step();
    }
    let stats = &h.engine.stats;
    assert_eq!(stats.frames.len(), 120);
    assert_eq!(stats.draws.len(), 120);
    let updates = stats.updates.spread();
    assert!(updates.max >= 25.0, "the slow tick is the largest: {updates:?}");
    assert!(updates.p99 >= 25.0, "2 frames in 120 is more than 1%: {updates:?}");
    assert!(updates.p50 < 5.0, "the typical tick is fast: {updates:?}");
    assert!(stats.update_ms < 25.0, "the smoothed figure has let the spike fade: {}", stats.update_ms);
}
