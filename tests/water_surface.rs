//! Deterministic CPU 1D spring-wave water surface (`sim::WaterSurface`).
//!
//! Pure CPU tests (no GPU dependency): splash propagation, Hooke oscillation and damping to rest,
//! fast Time Bubble (`rate = 4.0`) stability, wind ripple excitation via `wind_at`, Time Bubble
//! freezing (`rate = 0.0`) and local slowing (`rate = 0.25`), `surface_y_at` /
//! `surface_y_interpolated` accuracy & endpoint clamping, `Rewind` + `StateHash` bit-identical
//! replay, and zero heap allocations under a counting global allocator.

use voidlith::prelude::*;
use voidlith::sim::{MAX_WATER_COLS, Rewind, StateHash, WaterSurface};
use voidlith::sim::bubbles::{BubbleShape, Bubbles};
use voidlith::sim::weather::{GUST_LENGTH, GUST_SPEED};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn allocs() -> u64 {
    ALLOCATIONS.with(|c| c.get())
}

fn water_hash(surface: &WaterSurface) -> u64 {
    let mut h = StateHash::new();
    surface.hash_into(&mut h);
    h.finish()
}

#[test]
fn constructors_accessors_and_clamped_height_queries() {
    // Plain Copy semantics.
    let a = WaterSurface::new(20.0, 100.0, 80.0, 17).tension(0.03).damping(0.02).spread(0.22).wind_ripple(0.05);
    let b: WaterSurface = a;
    assert_eq!(a, b);
    assert_eq!(a.cols(), 17);
    assert_eq!(a.min_x(), 20.0);
    assert_eq!(a.max_x(), 100.0);
    assert_eq!(a.surface_y(), 80.0);
    assert_eq!(a.heights().len(), 17);
    assert_eq!(a.prev_heights().len(), 17);
    assert_eq!(a.velocities().len(), 17);
    assert_eq!(a.col_x(0), 20.0);
    assert_eq!(a.col_x(8), 60.0);
    assert_eq!(a.col_x(16), 100.0);

    // Clamping cols to 2..=MAX_WATER_COLS and normalizing swapped bounds.
    let small = WaterSurface::new(90.0, 10.0, 50.0, 1);
    assert_eq!(small.cols(), 2);
    assert_eq!(small.min_x(), 10.0);
    assert_eq!(small.max_x(), 90.0);

    let big = WaterSurface::new(0.0, 256.0, 50.0, MAX_WATER_COLS + 64);
    assert_eq!(big.cols(), MAX_WATER_COLS);

    // Linear interpolation across columns & alpha, plus clamping outside [min_x, max_x].
    let mut s = WaterSurface::new(0.0, 40.0, 100.0, 5); // x = 0, 10, 20, 30, 40
    s.prev_height[0] = -4.0;
    s.prev_height[1] = 0.0;
    s.prev_height[4] = 8.0;
    s.height[0] = 4.0;
    s.height[1] = 8.0;
    s.height[4] = -4.0;

    assert!((s.surface_y_at(-25.0) - 104.0).abs() < 1e-5, "left clamp");
    assert!((s.surface_y_at(0.0) - 104.0).abs() < 1e-5);
    assert!((s.surface_y_at(2.5) - 105.0).abs() < 1e-5, "quarter-step linear interp");
    assert!((s.surface_y_at(5.0) - 106.0).abs() < 1e-5, "midpoint linear interp");
    assert!((s.surface_y_at(40.0) - 96.0).abs() < 1e-5);
    assert!((s.surface_y_at(120.0) - 96.0).abs() < 1e-5, "right clamp");

    assert!((s.surface_y_interpolated(5.0, 0.0) - 98.0).abs() < 1e-5);
    assert!((s.surface_y_interpolated(5.0, 0.5) - 102.0).abs() < 1e-5);
    assert!((s.surface_y_interpolated(5.0, 1.0) - 106.0).abs() < 1e-5);
    assert!((s.surface_y_interpolated(120.0, 0.5) - 102.0).abs() < 1e-5);

    s.reset();
    assert!(s.heights().iter().all(|&h| h == 0.0));
    assert!(s.prev_heights().iter().all(|&h| h == 0.0));
    assert!(s.velocities().iter().all(|&v| v == 0.0));
}

#[test]
fn splash_propagates_oscillates_and_damps_back_to_rest() {
    let mut pond = WaterSurface::new(0.0, 160.0, 120.0, 41).idle_wave(0.0); // 4 px spacing
    pond.splash(32.0, 8.0, 10.0);

    // Track wave arrival at three progressively farther stations along the pond.
    let mut arrived = [None::<u64>; 3];
    let stations = [16usize, 24, 32]; // x = 64, 96, 128
    let mut center_min = 0.0f32;
    let mut center_max = 0.0f32;

    for tick in 0..80 {
        pond.tick(&Bubbles::EMPTY, 0.0, 0.0, GUST_LENGTH, GUST_SPEED, tick);
        let h_src = pond.heights()[8]; // x = 32
        center_max = center_max.max(h_src);
        center_min = center_min.min(h_src);

        for (k, &col) in stations.iter().enumerate() {
            if arrived[k].is_none() && pond.heights()[col].abs() > 0.2 {
                arrived[k] = Some(tick);
            }
        }
    }

    assert!(
        center_max > 5.0 && center_min < -1.0,
        "splash source must oscillate above and below rest (max={center_max}, min={center_min})"
    );
    let (t0, t1, t2) = (arrived[0].expect("wave reached x=64"), arrived[1].expect("wave reached x=96"), arrived[2].expect("wave reached x=128"));
    assert!(t0 < t1 && t1 < t2, "wave front must travel outward in order: t0={t0}, t1={t1}, t2={t2}");

    // Damps cleanly back to rest.
    for tick in 80..700 {
        pond.tick(&Bubbles::EMPTY, 0.0, 0.0, GUST_LENGTH, GUST_SPEED, tick);
    }
    let residual = pond.heights().iter().map(|h| h.abs()).fold(0.0f32, f32::max);
    assert!(residual < 0.05, "pond must damp back to rest, residual={residual}");
}

#[test]
fn wind_ripples_excite_surface_via_wind_at() {
    let mut calm = WaterSurface::new(0.0, 160.0, 90.0, 41).idle_wave(0.0);
    let mut windy = WaterSurface::new(0.0, 160.0, 90.0, 41).idle_wave(0.0);
    let mut steady_breeze = WaterSurface::new(0.0, 160.0, 90.0, 41).idle_wave(0.0);

    let mut max_windy = 0.0f32;
    let mut max_steady = 0.0f32;
    for tick in 0..120 {
        calm.tick(&Bubbles::EMPTY, 0.0, 0.5, 64.0, 0.04, tick);
        windy.tick(&Bubbles::EMPTY, 1.8, 0.6, 64.0, 0.04, tick);
        steady_breeze.tick(&Bubbles::EMPTY, 1.8, 0.0, 64.0, 0.04, tick);

        max_windy = max_windy.max(windy.heights().iter().map(|h| h.abs()).fold(0.0f32, f32::max));
        max_steady = max_steady.max(steady_breeze.heights().iter().map(|h| h.abs()).fold(0.0f32, f32::max));
    }

    assert!(calm.heights().iter().all(|&h| h == 0.0));
    assert!(max_windy > 0.1 && max_windy < 15.0, "gusting wind should excite bounded ripples, got {max_windy}");
    assert!(
        max_steady > 0.05 && max_steady < max_windy,
        "steady breeze should excite gentler ripples than gusty wind: steady={max_steady}, windy={max_windy}"
    );
}

#[test]
fn time_bubbles_freeze_slow_and_fast_rate_4_behave_locally_and_stably() {
    // 1. Freeze (rate = 0.0) on left half, normal (rate = 1.0) on right half.
    let mut pond = WaterSurface::new(0.0, 128.0, 100.0, 33);
    pond.splash(32.0, 6.0, 8.0);
    pond.splash(96.0, 6.0, 8.0);
    for tick in 0..4 {
        pond.tick(&Bubbles::EMPTY, 0.0, 0.0, GUST_LENGTH, GUST_SPEED, tick);
    }

    let mut freeze = Bubbles::default();
    assert!(freeze.set(1, BubbleShape::rect(Vec2::new(-10.0, 80.0), Vec2::new(64.0, 120.0)), 0.0));
    let saved_h: Vec<u32> = pond.heights()[..=16].iter().map(|h| h.to_bits()).collect();
    let saved_v: Vec<u32> = pond.velocities()[..=16].iter().map(|v| v.to_bits()).collect();
    let right_before = pond.heights()[24];

    for tick in 4..40 {
        pond.tick(&freeze, 1.5, 0.5, 64.0, 0.03, tick);
    }
    for i in 0..=16 {
        assert_eq!(pond.heights()[i].to_bits(), saved_h[i], "frozen col {i} height drifted");
        assert_eq!(pond.velocities()[i].to_bits(), saved_v[i], "frozen col {i} vel drifted");
        assert_eq!(pond.prev_heights()[i].to_bits(), saved_h[i], "frozen col {i} prev_height != height");
    }
    assert!((pond.heights()[24] - right_before).abs() > 1.0, "right half must continue moving");

    // 2. Slow bubble (rate = 0.25) slows wave locally while outside stays at 1x.
    let mut slow_pond = WaterSurface::new(0.0, 128.0, 100.0, 33).idle_wave(0.0);
    slow_pond.splash(64.0, 7.0, 6.0);
    let mut slow = Bubbles::default();
    assert!(slow.set(2, BubbleShape::rect(Vec2::new(68.0, 80.0), Vec2::new(140.0, 120.0)), 0.25));
    for tick in 0..18 {
        slow_pond.tick(&slow, 0.0, 0.0, GUST_LENGTH, GUST_SPEED, tick);
    }
    assert!(slow_pond.heights()[8].abs() > 0.25, "normal side receives wave");
    assert!(
        slow_pond.heights()[24].abs() < slow_pond.heights()[8].abs() * 0.4,
        "slowed side ({}) must lag well behind normal side ({})",
        slow_pond.heights()[24].abs(),
        slow_pond.heights()[8].abs()
    );

    // 3. Fast bubble (rate = 4.0) stays finite and bounded even with high-energy splashes + wind.
    let mut fast_pond = WaterSurface::new(0.0, 128.0, 100.0, MAX_WATER_COLS);
    let mut fast = Bubbles::default();
    assert!(fast.set(3, BubbleShape::rect(Vec2::new(-10.0, 80.0), Vec2::new(140.0, 120.0)), 4.0));
    for tick in 0..240 {
        if tick % 30 == 0 {
            fast_pond.splash(20.0 + (tick as f32 % 90.0), 10.0, 6.0);
        }
        fast_pond.tick(&fast, 2.0, 0.7, 48.0, 0.05, tick);
        assert!(fast_pond.heights().iter().all(|h| h.is_finite() && h.abs() < 100.0), "height blew up at tick {tick}");
        assert!(fast_pond.velocities().iter().all(|v| v.is_finite() && v.abs() < 100.0), "vel blew up at tick {tick}");
    }
}

#[test]
fn rewind_ring_restore_and_replay_match_state_hash_bit_identically() {
    let mut bubbles = Bubbles::default();
    bubbles.set(1, BubbleShape::circle(Vec2::new(40.0, 100.0), 18.0), 0.25);
    bubbles.set(2, BubbleShape::rect(Vec2::new(84.0, 80.0), Vec2::new(104.0, 120.0)), 0.0);
    bubbles.set(3, BubbleShape::circle(Vec2::new(116.0, 100.0), 12.0), 3.0);

    let mut surface = WaterSurface::new(0.0, 128.0, 100.0, 64);
    let mut ring: Rewind<WaterSurface> = Rewind::new(64);

    let step = |s: &mut WaterSurface, tick: u64| {
        if tick == 0 || tick == 20 {
            s.splash(24.0 + tick as f32, 6.0, 8.0);
        }
        s.tick(&bubbles, 1.5, 0.5, 64.0, 0.04, tick);
    };

    for tick in 0..60 {
        ring.record(tick, &surface);
        step(&mut surface, tick);
    }
    let end_first = surface;
    let hash_first = water_hash(&end_first);

    // Restore tick 15 from Rewind ring and replay ticks 15..60.
    assert_eq!(ring.restore(15, &mut surface), Some(15));
    assert_ne!(water_hash(&surface), hash_first);
    for tick in 15..60 {
        step(&mut surface, tick);
    }
    assert_eq!(surface, end_first, "replayed WaterSurface must be bit-identical");
    assert_eq!(water_hash(&surface), hash_first, "replayed StateHash must be bit-identical");
}

#[test]
fn construction_splash_tick_query_and_hash_allocate_zero_heap_bytes() {
    let mut bubbles = Bubbles::default();
    bubbles.set(1, BubbleShape::circle(Vec2::new(32.0, 100.0), 16.0), 0.25);
    bubbles.set(2, BubbleShape::rect(Vec2::new(80.0, 80.0), Vec2::new(128.0, 120.0)), 4.0);

    // Warm up thread-local allocator counter before measuring.
    let mut warm = WaterSurface::new(0.0, 128.0, 100.0, MAX_WATER_COLS);
    warm.splash(64.0, 5.0, 8.0);
    warm.tick(&bubbles, 1.2, 0.4, 64.0, 0.03, 0);
    let _ = water_hash(&warm);

    let before = allocs();
    let mut surface = WaterSurface::new(0.0, 128.0, 100.0, MAX_WATER_COLS);
    for tick in 0..120 {
        if tick % 20 == 0 {
            surface.splash(16.0 + (tick % 96) as f32, 4.0, 8.0);
        }
        surface.tick(&bubbles, 1.2, 0.4, 64.0, 0.03, tick);
        let y = surface.surface_y_at(64.5);
        let yi = surface.surface_y_interpolated(64.5, 0.5);
        assert!(y.is_finite() && yi.is_finite());
        assert_ne!(water_hash(&surface), 0);
    }
    let after = allocs();
    assert_eq!(after - before, 0, "WaterSurface allocated {} times on the heap", after - before);
}

#[test]
fn calm_idle_wave_develops_bounded_swell_obeys_time_bubbles_and_rewinds() {
    let mut living = WaterSurface::new(10.0, 70.0, 32.0, 31);
    let mut flat = WaterSurface::new(10.0, 70.0, 32.0, 31).idle_wave(0.0);
    assert!(living.idle_wave > 0.0);
    assert_eq!(flat.idle_wave, 0.0);

    let mut min_y = 32.0f32;
    let mut max_y = 32.0f32;
    for tick in 0..240 {
        living.tick(&Bubbles::EMPTY, 0.0, 0.0, GUST_LENGTH, GUST_SPEED, tick);
        flat.tick(&Bubbles::EMPTY, 0.0, 0.0, GUST_LENGTH, GUST_SPEED, tick);
        for x in (10..=70).step_by(4) {
            let y = living.surface_y_at(x as f32);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            assert_eq!(flat.surface_y_at(x as f32).to_bits(), 32.0f32.to_bits(), "idle_wave(0.0) must keep surface flat");
        }
    }
    assert!(min_y <= 31.5 && min_y >= 30.8, "calm water should crest above rest y=32, got min_y={min_y}");
    assert!(max_y >= 32.5 && max_y <= 33.2, "calm water should dip below rest y=32, got max_y={max_y}");

    // Mixed Time Bubbles + zero-wind Rewind replay is bit-identical and matches StateHash.
    let mut bubbles = Bubbles::default();
    bubbles.set(1, BubbleShape::rect(Vec2::new(10.0, 10.0), Vec2::new(28.0, 50.0)), 0.0);
    bubbles.set(2, BubbleShape::rect(Vec2::new(30.0, 10.0), Vec2::new(48.0, 50.0)), 0.25);
    bubbles.set(3, BubbleShape::rect(Vec2::new(50.0, 10.0), Vec2::new(72.0, 50.0)), 2.0);

    let mut surf = WaterSurface::new(10.0, 70.0, 32.0, 31);
    let mut ring: Rewind<WaterSurface> = Rewind::new(64);
    for tick in 0..60 {
        ring.record(tick, &surf);
        surf.tick(&bubbles, 0.0, 0.0, GUST_LENGTH, GUST_SPEED, tick);
    }
    // Frozen columns stay bit-identically 0.0 while unfrozen columns move.
    for i in 0..=9 {
        assert_eq!(surf.heights()[i].to_bits(), 0.0f32.to_bits(), "frozen col {i} must stay 0.0 under idle_wave");
    }
    assert!(surf.heights()[15..].iter().any(|h| h.abs() > 0.1), "unfrozen columns must swell under idle_wave");

    let end_first = surf;
    let hash_first = water_hash(&end_first);
    assert_eq!(ring.restore(20, &mut surf), Some(20));
    assert_ne!(water_hash(&surf), hash_first);
    for tick in 20..60 {
        surf.tick(&bubbles, 0.0, 0.0, GUST_LENGTH, GUST_SPEED, tick);
    }
    assert_eq!(surf, end_first, "zero-wind idle_wave rewind replay must be bit-identical");
    assert_eq!(water_hash(&surf), hash_first, "zero-wind idle_wave rewind StateHash must be bit-identical");
}
