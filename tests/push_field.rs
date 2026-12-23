//! Deterministic CPU Push Field (`sim::PushField`), `Rope::tick_with_pushes`, and interactive
//! `.sway()` foliage (+ fluid velocity coupling) (ADR-0002).

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::batch::StaticBatch;
use voidlith::gfx::fluid::FluidSettings;
use voidlith::sim::{MAX_PUSHES, PushField, Rope, StateHash};
use voidlith::sim::bubbles::{BubbleShape, Bubbles};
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

fn push_hash(field: &PushField) -> u64 {
    let mut h = StateHash::new();
    field.hash_into(&mut h);
    h.finish()
}

fn rope_hash(rope: &Rope) -> u64 {
    let mut h = StateHash::new();
    rope.hash_into(&mut h);
    h.finish()
}

// ---------------------------------------------------------------------------
// 1. Pure CPU PushField unit, determinism & zero-allocation tests
// ---------------------------------------------------------------------------

#[test]
fn wake_blast_and_gust_radial_falloff_and_temporal_envelopes() {
    // Wake: exact quadratic radial falloff and damped spring-back overshoot.
    let mut wake = PushField::new();
    assert!(wake.is_empty());
    assert_eq!(wake.len(), 0);
    wake.wake(Vec2::new(50.0, 50.0), Vec2::new(4.0, -2.0), 20.0, 20.0);
    assert_eq!(wake.len(), 1);
    assert!(!wake.is_empty());

    // Center (d = 0): full velocity at t = 0.
    assert!((wake.sample(Vec2::new(50.0, 50.0)) - Vec2::new(4.0, -2.0)).length() < 1e-5);
    // Half radius (d = 10): u = 0.5 => falloff = 0.25.
    assert!((wake.sample(Vec2::new(60.0, 50.0)) - Vec2::new(1.0, -0.5)).length() < 1e-5);
    // At and beyond radius: zero.
    assert_eq!(wake.sample(Vec2::new(70.0, 50.0)), Vec2::ZERO);
    assert_eq!(wake.sample(Vec2::new(90.0, 50.0)), Vec2::ZERO);

    // Advance 8 ticks (t = 0.4): cos(0.4 * 1.25 * TAU) = cos(PI) = -1.0 => negative rebound!
    for _ in 0..8 {
        wake.tick(&Bubbles::EMPTY);
    }
    let rebound = wake.sample(Vec2::new(50.0, 50.0));
    let expected_env = (-3.0f32 * 0.4).exp() * (0.4f32 * std::f32::consts::TAU * 1.25).cos();
    assert!(rebound.x < -0.5, "wake should spring back in opposite direction at t=0.4, got {rebound:?}");
    assert!((rebound.x - 4.0 * expected_env).abs() < 1e-4, "expected {}, got {}", 4.0 * expected_env, rebound.x);

    // Advance remaining 12 ticks (t = 1.0): entry expires and is compacted out.
    for _ in 0..12 {
        wake.tick(&Bubbles::EMPTY);
    }
    assert!(wake.is_empty());
    assert_eq!(wake.sample(Vec2::new(50.0, 50.0)), Vec2::ZERO);

    // Blast: outward radial direction, zero at exact center (d < 1e-4), damped spring-back.
    let mut blast = PushField::new();
    blast.blast(Vec2::new(100.0, 40.0), 8.0, 40.0, 10.0);
    assert_eq!(blast.sample(Vec2::new(100.0, 40.0)), Vec2::ZERO, "blast at exact center is zero");
    assert_eq!(blast.sample(Vec2::new(100.00005, 40.0)), Vec2::ZERO, "blast within 1e-4 is zero");
    let right = blast.sample(Vec2::new(120.0, 40.0)); // d = 20, u = 0.5, falloff = 0.25 => +2.0 x
    let left = blast.sample(Vec2::new(80.0, 40.0));
    assert!((right - Vec2::new(2.0, 0.0)).length() < 1e-5, "right blast={right:?}");
    assert!((left - Vec2::new(-2.0, 0.0)).length() < 1e-5, "left blast={left:?}");
    for _ in 0..4 {
        blast.tick(&Bubbles::EMPTY);
    }
    assert!(blast.sample(Vec2::new(120.0, 40.0)).x < 0.0, "blast rebounds inward at t=0.4");

    // Gust: smooth monotonic linear decay (1 - t), no sign flip.
    let mut gust = PushField::new();
    gust.gust(Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0), 10.0, 10.0);
    let mut prev = gust.sample(Vec2::ZERO).x;
    assert!((prev - 10.0).abs() < 1e-5);
    for step in 1..10 {
        gust.tick(&Bubbles::EMPTY);
        let cur = gust.sample(Vec2::ZERO).x;
        let expected = 10.0 * (1.0 - step as f32 / 10.0);
        assert!((cur - expected).abs() < 1e-4, "step {step}: got {cur}, want {expected}");
        assert!(cur >= 0.0 && cur < prev, "gust decays monotonically without sign flip");
        prev = cur;
    }
    gust.tick(&Bubbles::EMPTY);
    assert!(gust.is_empty());
}

#[test]
fn bubbles_freeze_and_slow_push_field_entries_independently() {
    let mut bubbles = Bubbles::default();
    assert!(bubbles.set(1, BubbleShape::circle(Vec2::new(20.0, 20.0), 10.0), 0.0));
    assert!(bubbles.set(2, BubbleShape::circle(Vec2::new(100.0, 20.0), 10.0), 0.25));

    let mut field = PushField::new();
    field.gust(Vec2::new(20.0, 20.0), Vec2::new(4.0, 0.0), 10.0, 10.0); // frozen
    field.gust(Vec2::new(100.0, 20.0), Vec2::new(4.0, 0.0), 10.0, 10.0); // 0.25x speed
    field.gust(Vec2::new(200.0, 20.0), Vec2::new(4.0, 0.0), 10.0, 10.0); // normal 1.0x speed

    let frozen_initial = field.sample(Vec2::new(20.0, 20.0));
    let mut frozen_only = PushField::new();
    frozen_only.gust(Vec2::new(20.0, 20.0), Vec2::new(4.0, 0.0), 10.0, 10.0);
    let frozen_hash_before = push_hash(&frozen_only);

    for _ in 0..10 {
        field.tick(&bubbles);
        frozen_only.tick(&bubbles);
    }

    // Frozen entry is bit-identical and still alive.
    assert_eq!(push_hash(&frozen_only), frozen_hash_before, "frozen PushField must be bit-identical");
    assert_eq!(field.sample(Vec2::new(20.0, 20.0)), frozen_initial);
    // Normal entry expired after 10 ticks.
    assert_eq!(field.sample(Vec2::new(200.0, 20.0)), Vec2::ZERO);
    // Slow entry aged 10 * 0.25 = 2.5 / 10.0 => env = 0.75 => vel = 3.0.
    let slow = field.sample(Vec2::new(100.0, 20.0));
    assert!((slow.x - 3.0).abs() < 1e-5, "expected slowed gust 3.0, got {slow:?}");
    assert_eq!(field.len(), 2);
}

#[test]
fn deterministic_eviction_past_max_pushes_evicts_highest_progress_and_ties_by_lowest_index() {
    let mut field = PushField::new();

    // Fill 32 slots; give slot 5 a shorter decay_ticks so after 1 tick it has highest progress.
    for i in 0..MAX_PUSHES {
        let decay = if i == 5 { 4.0 } else { 100.0 };
        field.gust(Vec2::new(i as f32 * 50.0, 0.0), Vec2::new(1.0, 0.0), 10.0, decay);
    }
    assert_eq!(field.len(), MAX_PUSHES);
    field.tick(&Bubbles::EMPTY);

    // Slot 5 has progress 1/4 = 0.25; all others have 1/100 = 0.01.
    // Adding a 33rd entry must evict slot 5 (at x = 250.0).
    field.gust(Vec2::new(5000.0, 0.0), Vec2::new(2.0, 0.0), 10.0, 100.0);
    assert_eq!(field.len(), MAX_PUSHES);
    assert_eq!(field.sample(Vec2::new(250.0, 0.0)), Vec2::ZERO, "highest progress slot 5 must be evicted");
    assert!(field.sample(Vec2::new(5000.0, 0.0)).x > 1.9, "new entry must be present");
    assert!(field.sample(Vec2::new(0.0, 0.0)).x > 0.9, "slot 0 must still be present");

    // Now all remaining original entries (slots 0..4, 6..31) have equal progress 0.01 (and new entry has 0.0).
    // Adding another entry must tie-break by lowest index -> evict slot 0 (x = 0.0)!
    field.gust(Vec2::new(6000.0, 0.0), Vec2::new(3.0, 0.0), 10.0, 100.0);
    assert_eq!(field.len(), MAX_PUSHES);
    assert_eq!(field.sample(Vec2::new(0.0, 0.0)), Vec2::ZERO, "tie-break must evict lowest index (x=0)");
    assert!(field.sample(Vec2::new(50.0, 0.0)).x > 0.9, "slot 1 (x=50) must still be present");
    assert!(field.sample(Vec2::new(6000.0, 0.0)).x > 2.9);

    // Next insertion evicts x = 50.0 (now lowest index with progress 0.01).
    field.gust(Vec2::new(7000.0, 0.0), Vec2::new(3.0, 0.0), 10.0, 100.0);
    assert_eq!(field.sample(Vec2::new(50.0, 0.0)), Vec2::ZERO);
    assert!(field.sample(Vec2::new(100.0, 0.0)).x > 0.9);
}

#[test]
fn non_finite_and_invalid_inputs_are_sanitized() {
    let mut field = PushField::new();
    field.wake(Vec2::new(f32::NAN, 0.0), Vec2::ONE, 10.0, 10.0);
    field.wake(Vec2::ZERO, Vec2::new(f32::INFINITY, 0.0), 10.0, 10.0);
    field.wake(Vec2::ZERO, Vec2::ONE, 0.0, 10.0);
    field.wake(Vec2::ZERO, Vec2::ONE, -5.0, 10.0);
    field.wake(Vec2::ZERO, Vec2::ONE, 10.0, 0.0);
    field.wake(Vec2::ZERO, Vec2::ONE, 10.0, f32::NAN);
    field.blast(Vec2::new(0.0, f32::NEG_INFINITY), 5.0, 10.0, 10.0);
    field.blast(Vec2::ZERO, f32::NAN, 10.0, 10.0);
    field.blast(Vec2::ZERO, 5.0, -1.0, 10.0);
    field.gust(Vec2::ZERO, Vec2::new(0.0, f32::NAN), 10.0, 10.0);
    field.gust(Vec2::ZERO, Vec2::ONE, f32::INFINITY, 10.0);
    field.gust(Vec2::ZERO, Vec2::ONE, 10.0, -2.0);
    assert!(field.is_empty(), "all invalid inputs must be ignored");

    field.wake(Vec2::new(10.0, 10.0), Vec2::new(2.0, 0.0), 15.0, 10.0);
    assert_eq!(field.len(), 1);
    assert_eq!(field.sample(Vec2::new(f32::NAN, 10.0)), Vec2::ZERO);
    assert_eq!(field.sample(Vec2::new(10.0, f32::INFINITY)), Vec2::ZERO);

    field.clear();
    assert!(field.is_empty());
    assert_eq!(field, PushField::new(), "cleared PushField equals a fresh one");
}

#[test]
fn state_hash_and_rewind_determinism_are_bit_identical() {
    let mut bubbles = Bubbles::default();
    bubbles.set(1, BubbleShape::circle(Vec2::new(40.0, 40.0), 25.0), 0.5);

    let mut field = PushField::new();
    let step = |f: &mut PushField, tick: u64| {
        if tick.is_multiple_of(7) {
            f.wake(Vec2::new(tick as f32 * 3.0, 40.0), Vec2::new(2.5, -0.5), 30.0, 18.0);
        }
        if tick % 13 == 3 {
            f.blast(Vec2::new(60.0, 35.0), 6.0, 40.0, 14.0);
        }
        if tick % 11 == 5 {
            f.gust(Vec2::new(25.0, 40.0), Vec2::new(-1.5, 0.2), 35.0, 22.0);
        }
        f.tick(&bubbles);
    };

    for tick in 0..25 {
        step(&mut field, tick);
    }
    let snapshot: PushField = field; // Copy snapshot
    let hash_25 = push_hash(&snapshot);

    for tick in 25..80 {
        step(&mut field, tick);
    }
    let end_first = field;
    let hash_80_first = push_hash(&end_first);
    assert_ne!(hash_25, hash_80_first);

    // Rewind and replay.
    field = snapshot;
    assert_eq!(push_hash(&field), hash_25);
    for tick in 25..80 {
        step(&mut field, tick);
    }
    assert_eq!(field, end_first, "replayed PushField must be bit-identical");
    assert_eq!(push_hash(&field), hash_80_first, "replayed StateHash must be bit-identical");
}

#[test]
fn push_field_and_rope_tick_with_pushes_allocate_zero_heap_bytes() {
    let mut bubbles = Bubbles::default();
    bubbles.set(1, BubbleShape::circle(Vec2::new(50.0, 40.0), 20.0), 0.5);

    let mut field = PushField::new();
    let mut rope = Rope::hanging(Vec2::new(50.0, 10.0), 16, 4.0);

    // Warm-up.
    field.wake(Vec2::new(50.0, 30.0), Vec2::new(2.0, 0.0), 30.0, 15.0);
    rope.tick_with_pushes(None, &bubbles, Vec2::ZERO, 0.0, 64.0, 0.0, 0, &field);
    field.tick(&bubbles);
    let _ = push_hash(&field);

    let before = allocs();
    for tick in 1..120u64 {
        field.wake(Vec2::new(40.0 + (tick % 10) as f32, 35.0), Vec2::new(1.5, 0.0), 25.0, 12.0);
        if tick.is_multiple_of(5) {
            field.blast(Vec2::new(45.0, 40.0), 3.0, 30.0, 10.0);
        }
        rope.tick_with_pushes(None, &bubbles, Vec2::new(0.5, 0.0), 0.2, 64.0, 0.04, tick, &field);
        let _ = field.sample(Vec2::new(50.0, 40.0));
        field.tick(&bubbles);
        let _ = push_hash(&field);
    }
    let after = allocs();
    assert_eq!(after - before, 0, "PushField + Rope::tick_with_pushes allocated {} times", after - before);
}

// ---------------------------------------------------------------------------
// 2. Rope::tick_with_pushes coupling & bit-identity tests
// ---------------------------------------------------------------------------

#[test]
fn rope_tick_with_pushes_deflects_hanging_rope_and_empty_matches_tick_bit_identically() {
    let mut via_tick = Rope::hanging(Vec2::new(60.0, 10.0), 12, 4.0);
    via_tick.wind_scale = 0.35;
    let mut via_empty_pushes = via_tick;
    let empty = PushField::new();

    for tick in 0..80 {
        via_tick.tick(None, &Bubbles::EMPTY, Vec2::new(1.2, 0.0), 0.4, 64.0, 0.05, tick);
        via_empty_pushes.tick_with_pushes(None, &Bubbles::EMPTY, Vec2::new(1.2, 0.0), 0.4, 64.0, 0.05, tick, &empty);
    }
    assert_eq!(via_tick, via_empty_pushes, "Rope::tick must be bit-identical to empty PushField");
    assert_eq!(rope_hash(&via_tick), rope_hash(&via_empty_pushes));

    // Default hanging rope (wind_scale == 0.0) still deflects cleanly under a PushField wake & blast.
    let mut calm = Rope::hanging(Vec2::new(60.0, 10.0), 12, 4.0);
    let mut pushed = calm;
    let mut field = PushField::new();
    field.wake(Vec2::new(60.0, 42.0), Vec2::new(1.5, 0.0), 40.0, 30.0);

    for tick in 0..10 {
        calm.tick(None, &Bubbles::EMPTY, Vec2::ZERO, 0.0, 64.0, 0.0, tick);
        pushed.tick_with_pushes(None, &Bubbles::EMPTY, Vec2::ZERO, 0.0, 64.0, 0.0, tick, &field);
        field.tick(&Bubbles::EMPTY);
    }
    assert!((calm.nodes()[11].x - 60.0).abs() < 1e-4);
    assert!(pushed.nodes()[11].x > 66.0, "wake should deflect hanging rope right, got x={}", pushed.nodes()[11].x);

    // Blast to the left of a hanging rope pushes it right; blast to the right pushes it left.
    let mut left_blast_rope = Rope::hanging(Vec2::new(60.0, 10.0), 10, 4.0);
    let mut right_blast_rope = left_blast_rope;
    let mut left_blast = PushField::new();
    left_blast.blast(Vec2::new(45.0, 35.0), 2.5, 40.0, 15.0);
    let mut right_blast = PushField::new();
    right_blast.blast(Vec2::new(75.0, 35.0), 2.5, 40.0, 15.0);

    for tick in 0..8 {
        left_blast_rope.tick_with_pushes(None, &Bubbles::EMPTY, Vec2::ZERO, 0.0, 64.0, 0.0, tick, &left_blast);
        right_blast_rope.tick_with_pushes(None, &Bubbles::EMPTY, Vec2::ZERO, 0.0, 64.0, 0.0, tick, &right_blast);
        left_blast.tick(&Bubbles::EMPTY);
        right_blast.tick(&Bubbles::EMPTY);
    }
    assert!(left_blast_rope.nodes()[9].x > 64.0, "blast on left pushes rope right: {}", left_blast_rope.nodes()[9].x);
    assert!(right_blast_rope.nodes()[9].x < 56.0, "blast on right pushes rope left: {}", right_blast_rope.nodes()[9].x);
}

// ---------------------------------------------------------------------------
// 3. Headless GPU interactive .sway() foliage + fluid + custom material tests
// ---------------------------------------------------------------------------

fn make_headless(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() };
    let mut hl = Headless::new(cfg, 1).unwrap();
    hl.renderer.settings.sky_top = Color::BLACK;
    hl.renderer.settings.sky_bottom = Color::BLACK;
    hl.renderer.settings.lighting = false;
    hl
}

/// A 3x10 white reed with its pivot at the middle of its base (1, 10).
fn make_reed(h: &mut Headless) -> Sprite {
    let rows = ["WWW"; 10];
    h.renderer.sprite_from_rows(&rows, &[('W', 0xffffff)], (1, 10))
}

/// Leftmost lit x on `row` inside `x_range` (for isolating one reed in a multi-reed scene).
fn lit_x_in(img: &(u32, u32, Vec<u8>), y: u32, x_range: std::ops::Range<u32>) -> Option<u32> {
    let (w, _, px) = img;
    x_range.into_iter().find(|&x| px[((y * w + x) * 4) as usize] > 128)
}

#[test]
fn sway_sprites_bend_away_from_blast_and_follow_wake_with_fluid_off() {
    let mut h = make_headless(96, 48);
    assert!(h.renderer.settings.fluid.is_none());
    let reed = make_reed(&mut h);

    // 1. Blast at (48, 40) between a left reed at (36, 40) and right reed at (60, 40).
    // Also place a non-swaying reed at (48, 20) inside the blast radius to verify it is unaffected.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        f.push_blast(Vec2::new(48.0, 40.0), 4.0, 30.0);
        assert_eq!(f.push_count(), 1);
        f.sprite(reed, Vec2::new(36.0, 40.0)).sway(3.0);
        f.sprite(reed, Vec2::new(60.0, 40.0)).sway(3.0);
        f.sprite(reed, Vec2::new(48.0, 20.0)); // non-swaying sprite inside blast radius
    }
    h.render();
    let img = h.renderer.read_final();

    // Left reed base at x=35..=37, row 39; top row is y=30. Should lean strongly left (< 35 - 1).
    let left_base = lit_x_in(&img, 39, 20..46).expect("left reed base");
    let left_top = lit_x_in(&img, 30, 20..46).expect("left reed top");
    assert_eq!(left_base, 35);
    assert!(left_top < left_base - 1, "left reed must bend left away from blast: top={left_top}, base={left_base}");

    // Right reed base at x=59..=61, row 39; top row is y=30. Should lean strongly right (> 59 + 1).
    let right_base = lit_x_in(&img, 39, 50..85).expect("right reed base");
    let right_top = lit_x_in(&img, 30, 50..85).expect("right reed top");
    assert_eq!(right_base, 59);
    assert!(right_top > right_base + 1, "right reed must bend right away from blast: top={right_top}, base={right_base}");

    // Non-swaying reed at (48, 20): top row y=10 and base row y=19 align exactly at x=47.
    assert_eq!(lit_x_in(&img, 10, 40..56), Some(47), "non-swaying sprite top unaffected");
    assert_eq!(lit_x_in(&img, 19, 40..56), Some(47), "non-swaying sprite base unaffected");

    // 2. One-frame wake to the right bends swaying reed right.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        f.push_wake(Vec2::new(48.0, 40.0), Vec2::new(3.0, 0.0), 20.0);
        f.sprite(reed, Vec2::new(48.0, 40.0)).sway(2.0);
    }
    h.render();
    let img_wake = h.renderer.read_final();
    let wake_base = lit_x_in(&img_wake, 39, 30..70).unwrap();
    let wake_top = lit_x_in(&img_wake, 30, 30..70).unwrap();
    assert_eq!(wake_base, 47);
    assert_eq!(wake_top, wake_base + 6, "wake of 3.0 * sway 2.0 shifts top row +6 px");

    // 3. Persistent PushField bends forward at t=0, springs back in reverse at t=0.4, and returns straight after decay.
    let mut field = PushField::new();
    field.wake(Vec2::new(48.0, 40.0), Vec2::new(4.0, 0.0), 24.0, 10.0);
    let render_with_field = |h: &mut Headless, pf: &PushField| -> (u32, u32) {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        f.push_field(pf);
        f.sprite(reed, Vec2::new(48.0, 40.0)).sway(2.0);
        h.render();
        let img = h.renderer.read_final();
        (lit_x_in(&img, 39, 10..86).unwrap(), lit_x_in(&img, 30, 10..86).unwrap())
    };
    let (b0, t0) = render_with_field(&mut h, &field);
    assert!(t0 > b0 + 5, "initial push leans strongly right: top={t0}, base={b0}");
    for _ in 0..4 {
        field.tick(&Bubbles::EMPTY);
    }
    let (b4, t4) = render_with_field(&mut h, &field);
    assert!(t4 < b4, "damped spring-back at t=0.4 leans left: top={t4}, base={b4}");
    for _ in 0..6 {
        field.tick(&Bubbles::EMPTY);
    }
    assert!(field.is_empty());
    let (b10, t10) = render_with_field(&mut h, &field);
    assert_eq!(t10, b10, "after decay, reed returns straight upright");
}

#[test]
fn extreme_blast_clamps_extra_sway_safely() {
    let mut h = make_headless(96, 48);
    let reed = make_reed(&mut h); // height 10 => max_extra = max(10, 16) = 16 px

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        // Huge blast just to the left of the reed at (48, 40).
        f.push_blast(Vec2::new(44.0, 40.0), 10000.0, 40.0);
        f.sprite(reed, Vec2::new(48.0, 40.0)).sway(4.0);
    }
    h.render();
    let img = h.renderer.read_final();
    let base_x = lit_x_in(&img, 39, 0..96).expect("base row still drawn");
    let top_x = lit_x_in(&img, 30, 0..96).expect("top row still drawn cleanly inside clamped quad");
    assert_eq!(base_x, 47);
    assert_eq!(top_x, base_x + 16, "extra sway must clamp exactly to max(size.y, 16.0) = 16 px");

    // Verify every single row of the 10px reed is intact (3 white pixels wide) — zero quad tearing!
    for y in 30..=39 {
        let count = (0..96u32).filter(|&x| img.2[((y * img.0 + x) * 4) as usize] > 128).count();
        assert_eq!(count, 3, "row {y} must remain 3px wide without tearing, got {count}");
    }
}

#[test]
fn sway_sprites_and_static_batches_couple_to_fluid_velocity_and_rebind_on_toggle() {
    let mut h = make_headless(96, 48);
    h.renderer.settings.fluid = Some(FluidSettings::default());
    let reed = make_reed(&mut h);

    // Put one reed in a StaticBatch too so we verify static batch rebinding as well.
    let mut batch = StaticBatch::new();
    batch.sprite(reed, Vec2::new(36.0, 36.0)).sway(4.0);
    h.renderer.static_batch(&batch).unwrap();

    // Build up rightward fluid velocity across (30..=66, 36).
    for _ in 0..20 {
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        f.fluid_impulse(Vec2::new(48.0, 36.0), Vec2::new(0.8, 0.0), 28.0);
        f.sprite(reed, Vec2::new(56.0, 36.0)).sway(4.0);
        f.sprite(reed, Vec2::new(48.0, 18.0)); // non-swaying control inside fluid region, separate row band
        h.render();
    }
    let img_on = h.renderer.read_final();

    // Dynamic swaying reed at x=56 bends right with fluid flow.
    let dyn_base = lit_x_in(&img_on, 35, 50..76).expect("dynamic reed base");
    let dyn_top = lit_x_in(&img_on, 26, 54..80).expect("dynamic reed top");
    assert_eq!(dyn_base, 55);
    assert!(dyn_top > dyn_base + 1, "swaying sprite must bend right with fluid velocity: top={dyn_top}, base={dyn_base}");

    // Static-batched swaying reed at x=36 also bends right with fluid flow.
    let batch_base = lit_x_in(&img_on, 35, 28..48).expect("batched reed base");
    let batch_top = lit_x_in(&img_on, 26, 28..54).expect("batched reed top");
    assert_eq!(batch_base, 35);
    assert!(batch_top > batch_base + 1, "batched swaying sprite must also bend with fluid: top={batch_top}, base={batch_base}");

    // Non-swaying control sprite at (48, 18) stays completely vertical (rows 8..=17 at x=47).
    assert_eq!(lit_x_in(&img_on, 17, 40..56), Some(47));
    assert_eq!(lit_x_in(&img_on, 8, 40..56), Some(47));

    // Toggle fluid OFF: swaying reeds return straight immediately (sprite_bg rebinds to stand-in).
    h.renderer.settings.fluid = None;
    for _ in 0..2 {
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        f.sprite(reed, Vec2::new(56.0, 36.0)).sway(4.0);
        h.render();
    }
    let img_off = h.renderer.read_final();
    assert_eq!(lit_x_in(&img_off, 26, 54..80), Some(55), "with fluid off dynamic reed stands straight");
    assert_eq!(lit_x_in(&img_off, 26, 28..54), Some(35), "with fluid off batched reed stands straight");

    // Toggle fluid back ON at half-res (scale = 2): sprite_bg and batches rebind cleanly and bend again.
    h.renderer.settings.fluid = Some(FluidSettings { half: true, ..FluidSettings::default() });
    for _ in 0..20 {
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        f.fluid_impulse(Vec2::new(48.0, 36.0), Vec2::new(0.8, 0.0), 28.0);
        f.sprite(reed, Vec2::new(56.0, 36.0)).sway(4.0);
        h.render();
    }
    let img_half = h.renderer.read_final();
    let half_top = lit_x_in(&img_half, 26, 54..80).expect("half-res dynamic reed top");
    assert!(half_top > 56, "half-res fluid must also bend swaying reed: top={half_top}");
}

#[test]
fn custom_material_compiles_and_sways_with_push_field() {
    let mut h = make_headless(64, 40);
    let reed = make_reed(&mut h);
    let green = h
        .renderer
        .material_wgsl(
            "foliage_tint.wgsl",
            "fn material(in: MaterialIn) -> MaterialOut {\n    var out = standard(in);\n    out.albedo = vec3f(0.0, 1.0, 0.0);\n    out.lit = false;\n    return out;\n}\n",
        )
        .unwrap();

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 20.0));
        f.push_wake(Vec2::new(32.0, 32.0), Vec2::new(3.0, 0.0), 20.0);
        f.sprite(reed, Vec2::new(32.0, 32.0)).sway(2.0).material(green);
    }
    h.render();
    let img = h.renderer.read_final();
    let green_x = |y: u32| -> Option<u32> {
        (0..img.0).find(|&x| {
            let i = ((y * img.0 + x) * 4) as usize;
            img.2[i] == 0 && img.2[i + 1] > 200 && img.2[i + 2] == 0
        })
    };
    let base_x = green_x(31).expect("custom material base row");
    let top_x = green_x(22).expect("custom material top row");
    assert_eq!(base_x, 31);
    assert_eq!(top_x, base_x + 6, "custom material swaying sprite must bend identically with PushField");
}

#[test]
fn frame_push_field_recording_allocates_zero_heap_bytes() {
    let mut h = make_headless(64, 32);
    let reed = make_reed(&mut h);
    let mut field = PushField::new();
    for i in 0..8 {
        field.wake(Vec2::new(i as f32 * 6.0, 24.0), Vec2::new(2.0, 0.0), 16.0, 20.0);
    }

    // Warm-up frame.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 16.0));
        f.push_field(&field);
        f.push_wake(Vec2::new(20.0, 24.0), Vec2::new(1.0, 0.0), 10.0);
        f.push_blast(Vec2::new(40.0, 24.0), 3.0, 10.0);
        f.sprite(reed, Vec2::new(32.0, 24.0)).sway(2.0);
    }
    h.render();

    let before = allocs();
    for _ in 0..20 {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 16.0));
        f.push_field(&field);
        f.push_wake(Vec2::new(20.0, 24.0), Vec2::new(1.0, 0.0), 10.0);
        f.push_blast(Vec2::new(40.0, 24.0), 3.0, 10.0);
        f.sprite(reed, Vec2::new(32.0, 24.0)).sway(2.0);
    }
    let after = allocs();
    assert_eq!(after - before, 0, "Frame::push_field / push_wake / push_blast allocated {} times", after - before);
}
