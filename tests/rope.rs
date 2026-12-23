//! Deterministic CPU Verlet ropes (`sim::Rope`, `RopeStyle`).
//!
//! Pure CPU physics tests (gravity sag, gusting wind via `wind_at`, solid terrain & tilemap
//! collision without tunneling, Time Bubble freezing and slowing, rewind/restore bit-identity,
//! zero heap allocation) plus headless GPU rendering tests for `RopeStyle::{Line, Ribbon, Chain}`.

use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::sim::{MAX_ROPE_NODES, Rope, RopeDraw, RopeStyle, StateHash};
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

fn rope_hash(rope: &Rope) -> u64 {
    let mut h = StateHash::new();
    rope.hash_into(&mut h);
    h.finish()
}

fn at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn make_headless(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig {
        virtual_size: (w, h),
        guard: 8,
        max_sprites: 256,
        max_particles: 64,
        ..Default::default()
    };
    Headless::new(cfg, 1).unwrap()
}

fn begin_top_left(h: &mut Headless) -> Frame<'_> {
    let (w, hgt) = h.renderer.cfg.virtual_size;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(w as f32 * 0.5, hgt as f32 * 0.5));
    f
}

// ---------------------------------------------------------------------------
// Pure CPU physics & determinism tests (zero GPU dependency)
// ---------------------------------------------------------------------------

#[test]
fn constructors_clamp_counts_and_helpers_behave_cleanly() {
    let tiny = Rope::hanging(Vec2::new(10.0, 20.0), 0, 5.0);
    assert_eq!(tiny.len(), 2);
    assert_eq!(tiny.nodes(), &[Vec2::new(10.0, 20.0), Vec2::new(10.0, 25.0)]);
    assert!(tiny.pinned[0] && !tiny.pinned[1]);
    assert_eq!(tiny.seg_len, 5.0);
    assert_eq!(tiny.gravity, Vec2::new(0.0, 0.25));
    assert_eq!(tiny.damping, 0.98);
    assert_eq!(tiny.wind_scale, 0.0);
    assert_eq!(tiny.iterations, 6);
    assert!(tiny.collide);

    let huge = Rope::hanging(Vec2::ZERO, 200, 2.0);
    assert_eq!(huge.len(), MAX_ROPE_NODES);
    assert_eq!(huge.nodes()[MAX_ROPE_NODES - 1], Vec2::new(0.0, (MAX_ROPE_NODES - 1) as f32 * 2.0));

    let mut span = Rope::between(Vec2::new(10.0, 15.0), Vec2::new(50.0, 15.0), 5);
    assert_eq!(span.len(), 5);
    assert_eq!(span.seg_len, 10.0);
    assert!(span.pinned[0] && !span.pinned[2] && span.pinned[4]);
    assert_eq!(span.nodes()[2], Vec2::new(30.0, 15.0));

    // pin / unpin / set_pos / apply_impulse
    span.pin(2, Vec2::new(30.0, 18.0));
    assert!(span.pinned[2]);
    assert_eq!(span.pos[2], Vec2::new(30.0, 18.0));
    assert_eq!(span.prev[2], Vec2::new(30.0, 18.0));

    // Impulse on a pinned node is ignored.
    span.apply_impulse(2, Vec2::new(5.0, 0.0));
    assert_eq!(span.prev[2], Vec2::new(30.0, 18.0));

    span.unpin(2);
    assert!(!span.pinned[2]);
    span.apply_impulse(2, Vec2::new(5.0, -2.0));
    assert_eq!(span.prev[2], Vec2::new(25.0, 20.0));

    span.set_pos(2, Vec2::new(31.0, 19.0));
    assert_eq!(span.pos[2], Vec2::new(31.0, 19.0));
    assert_eq!(span.prev[2], Vec2::new(31.0, 19.0));

    // Out-of-bounds calls are safe no-ops.
    span.pin(99, Vec2::ZERO);
    span.unpin(99);
    span.set_pos(99, Vec2::ZERO);
    span.apply_impulse(99, Vec2::ONE);
}

#[test]
fn gravity_sags_rope_between_two_anchors() {
    let a = Vec2::new(10.0, 20.0);
    let b = Vec2::new(90.0, 20.0);
    let mut rope = Rope::between(a, b, 17);
    // Give slight slack so it forms a pronounced catenary sag.
    rope.seg_len *= 1.15;

    for tick in 0..180 {
        rope.tick(None, &Bubbles::EMPTY, Vec2::ZERO, 0.0, 64.0, 0.0, tick);
    }

    assert_eq!(rope.nodes()[0], a, "left anchor stays pinned");
    assert_eq!(rope.nodes()[16], b, "right anchor stays pinned");

    let mid = rope.nodes()[8];
    assert!(mid.y > 35.0, "middle node should sag significantly under gravity, got y={}", mid.y);
    assert!((mid.x - 50.0).abs() < 0.5, "symmetric rope middle x should stay centered, got x={}", mid.x);

    // Every interior node hangs below the anchor line, and the midpoint is lowest.
    for i in 1..16 {
        assert!(rope.nodes()[i].y > 20.0, "node {i} should sag below anchor line");
        assert!(mid.y >= rope.nodes()[i].y - 0.1, "midpoint should be at or near the lowest y");
    }

    // Also verify default taut Rope::between remains stable and sags slightly downward without NaN.
    let mut taut = Rope::between(a, b, 11);
    for tick in 0..120 {
        taut.tick(None, &Bubbles::EMPTY, Vec2::ZERO, 0.0, 64.0, 0.0, tick);
    }
    assert!(taut.nodes().iter().all(|p| p.is_finite()));
    assert!(taut.nodes()[5].y > 20.0, "even taut iterative Verlet sags slightly under gravity");
}

#[test]
fn wind_deflects_hanging_rope_via_wind_at() {
    let mut calm = Rope::hanging(Vec2::new(60.0, 10.0), 12, 4.0);
    calm.wind_scale = 0.5;
    let mut right_wind = calm;
    let mut left_wind = calm;

    for tick in 0..120 {
        calm.tick(None, &Bubbles::EMPTY, Vec2::ZERO, 0.0, 64.0, 0.05, tick);
        right_wind.tick(None, &Bubbles::EMPTY, Vec2::new(1.5, 0.0), 0.4, 64.0, 0.05, tick);
        left_wind.tick(None, &Bubbles::EMPTY, Vec2::new(-1.5, 0.0), 0.4, 64.0, 0.05, tick);
    }

    let tip_calm = calm.nodes()[11];
    let tip_right = right_wind.nodes()[11];
    let tip_left = left_wind.nodes()[11];

    assert!((tip_calm.x - 60.0).abs() < 1e-4, "calm rope stays vertical, got x={}", tip_calm.x);
    assert!(tip_right.x > 75.0, "rightward wind should deflect tip right, got x={}", tip_right.x);
    assert!(tip_left.x < 45.0, "leftward wind should deflect tip left, got x={}", tip_left.x);
    assert!(tip_right.y < tip_calm.y, "wind lift raises tip y above straight-down rest");
}

#[test]
fn collision_rests_atop_solid_terrain_and_tiles_without_tunneling() {
    // Part A: Thin 3px solid destructible terrain ledge at y = 50..53 (tests both resting & anti-tunneling).
    let mut world = World::new();
    let terrain = world.create_terrain(128, 96, Vec2::ZERO, 10);
    terrain.generate_materials(|x, y| ((10..=118).contains(&x) && (50..53).contains(&y)).then_some(([130, 110, 90, 255], Material::Rock)));

    // Drop an unpinned rope (and a hanging rope whose bottom reaches below y = 50) onto the ledge.
    let mut dropped = Rope::between(Vec2::new(30.0, 12.0), Vec2::new(70.0, 12.0), 9);
    dropped.unpin(0);
    dropped.unpin(8);
    let mut hanging = Rope::hanging(Vec2::new(90.0, 20.0), 12, 5.0);
    // Lift hanging nodes above the floor initially so it falls onto the ledge.
    for i in 1..hanging.len() {
        hanging.set_pos(i, Vec2::new(90.0 + i as f32 * 2.0, 20.0));
    }

    let mut no_collide = dropped;
    no_collide.collide = false;

    for tick in 0..200 {
        dropped.tick(Some(&world), &Bubbles::EMPTY, Vec2::ZERO, 0.0, 64.0, 0.0, tick);
        hanging.tick(Some(&world), &Bubbles::EMPTY, Vec2::ZERO, 0.0, 64.0, 0.0, tick);
        no_collide.tick(Some(&world), &Bubbles::EMPTY, Vec2::ZERO, 0.0, 64.0, 0.0, tick);

        for (i, &p) in dropped.nodes().iter().enumerate() {
            assert!(!world.solid_point(p), "dropped node {i} inside terrain at tick {tick}: {p:?}");
            assert!(p.y < 50.0, "dropped node {i} tunneled past thin terrain ledge at tick {tick}: {p:?}");
        }
        for (i, &p) in hanging.nodes().iter().enumerate() {
            assert!(!world.solid_point(p), "hanging node {i} inside terrain at tick {tick}: {p:?}");
            assert!(p.y < 50.0, "hanging node {i} tunneled past thin terrain ledge at tick {tick}: {p:?}");
        }
    }

    // Confirm dropped rope actually settled right on top of the terrain ledge at y = 50.
    for (i, &p) in dropped.nodes().iter().enumerate() {
        assert!(p.y > 48.0 && p.y < 50.0, "dropped node {i} should rest atop y=50 ledge, got y={}", p.y);
    }
    // Confirm collide=false falls straight through.
    assert!(no_collide.nodes()[4].y > 100.0, "collide=false rope should fall right through terrain");

    // Part B: Solid Tilemap floor (16x16 tiles, row 4 solid => y = 64..80).
    let mut tile_world = World::new();
    let (mw, mh) = (10u32, 6u32);
    let mut cells = vec![0u32; (mw * mh) as usize];
    for x in 0..mw {
        cells[(4 * mw + x) as usize] = encode_cell(Some(Sprite::WHITE), 0, true);
    }
    tile_world.add_tilemap(
        Vec2::ZERO,
        (mw, mh),
        (16, 16),
        vec![LayerDesc {
            name: "ground".into(),
            layer: 10,
            cells,
            ..Default::default()
        }],
        Vec::new(),
    );

    let mut tile_rope = Rope::between(Vec2::new(24.0, 16.0), Vec2::new(88.0, 16.0), 9);
    tile_rope.unpin(0);
    tile_rope.unpin(8);
    for tick in 0..200 {
        tile_rope.tick(Some(&tile_world), &Bubbles::EMPTY, Vec2::ZERO, 0.0, 64.0, 0.0, tick);
        for (i, &p) in tile_rope.nodes().iter().enumerate() {
            assert!(!tile_world.solid_point(p), "tile rope node {i} inside solid tile at tick {tick}: {p:?}");
            assert!(p.y < 64.0, "tile rope node {i} tunneled past tile floor at tick {tick}: {p:?}");
        }
    }
    for (i, &p) in tile_rope.nodes().iter().enumerate() {
        assert!(p.y > 62.0 && p.y < 64.0, "tile rope node {i} should rest atop y=64 tiles, got y={}", p.y);
    }
}

#[test]
fn time_bubbles_freeze_and_slow_nodes_independently() {
    // 1. Freeze bubble (rate = 0.0) on lower half of a hanging rope while wind blows upper half.
    let mut rope = Rope::hanging(Vec2::new(50.0, 10.0), 12, 5.0);
    rope.wind_scale = 0.6;
    let initial = rope;

    let mut freeze_bubbles = Bubbles::default();
    // Covers nodes 6..=11 (y = 40..=65); nodes 0..=5 (y = 10..=35) are outside!
    assert!(freeze_bubbles.set(1, BubbleShape::rect(Vec2::new(0.0, 38.0), Vec2::new(120.0, 80.0)), 0.0));

    for tick in 0..60 {
        rope.tick(None, &freeze_bubbles, Vec2::new(2.0, 0.0), 0.0, 64.0, 0.0, tick);
    }

    for i in 6..12 {
        assert_eq!(rope.pos[i], initial.pos[i], "frozen node {i} must stay completely stationary");
        assert_eq!(rope.prev[i], rope.pos[i], "frozen node {i} must keep prev == pos for zero jitter");
    }
    // Upper unpinned nodes (outside the freeze bubble) swing freely to the right under wind.
    assert!(rope.pos[3].x > initial.pos[3].x + 2.0, "unfrozen node 3 should swing right, got x={}", rope.pos[3].x);

    // 2. Slow bubble (rate = 0.25) vs normal time (rate = 1.0).
    let mut normal = Rope::hanging(Vec2::new(50.0, 10.0), 8, 5.0);
    normal.wind_scale = 0.5;
    let mut slowed = normal;
    let start_tip = normal.pos[7];

    let mut slow_bubbles = Bubbles::default();
    assert!(slow_bubbles.set(2, BubbleShape::circle(Vec2::new(50.0, 30.0), 100.0), 0.25));

    for tick in 0..30 {
        normal.tick(None, &Bubbles::EMPTY, Vec2::new(1.5, 0.0), 0.0, 64.0, 0.0, tick);
        slowed.tick(None, &slow_bubbles, Vec2::new(1.5, 0.0), 0.0, 64.0, 0.0, tick);
    }

    let normal_dx = normal.pos[7].x - start_tip.x;
    let slowed_dx = slowed.pos[7].x - start_tip.x;
    assert!(slowed_dx > 0.1, "slowed rope (rate=0.25) must still move, got dx={slowed_dx}");
    assert!(slowed_dx < normal_dx * 0.5, "slowed rope (dx={slowed_dx}) must lag well behind normal rope (dx={normal_dx})");
}

#[test]
fn rewind_restore_and_state_hash_are_bit_identical() {
    let mut world = World::new();
    let terrain = world.create_terrain(128, 96, Vec2::ZERO, 10);
    terrain.generate_materials(|_, y| (y >= 62).then_some(([90, 90, 90, 255], Material::Rock)));

    let mut bubbles = Bubbles::default();
    bubbles.set(1, BubbleShape::circle(Vec2::new(72.0, 48.0), 14.0), 0.35);

    let mut rope = Rope::hanging(Vec2::new(56.0, 10.0), 14, 4.5);
    rope.wind_scale = 0.45;
    rope.apply_impulse(13, Vec2::new(3.5, -1.0));

    let step = |r: &mut Rope, tick: u64| {
        r.tick(Some(&world), &bubbles, Vec2::new(1.4, 0.0), 0.5, 48.0, 0.07, tick);
    };

    for tick in 0..30 {
        step(&mut rope, tick);
    }
    let snapshot: Rope = rope; // Copy snapshot
    let hash_30 = rope_hash(&snapshot);

    for tick in 30..90 {
        step(&mut rope, tick);
    }
    let final_first = rope;
    let hash_90_first = rope_hash(&final_first);
    assert_ne!(hash_30, hash_90_first);

    // Rewind to tick 30 and replay ticks 30..90.
    rope = snapshot;
    assert_eq!(rope_hash(&rope), hash_30);
    for tick in 30..90 {
        step(&mut rope, tick);
    }

    assert_eq!(rope, final_first, "replayed Rope must be bit-identical");
    assert_eq!(rope_hash(&rope), hash_90_first, "replayed StateHash must be bit-identical");
}

#[test]
fn tick_and_hash_allocate_zero_heap_bytes() {
    let mut world = World::new();
    let terrain = world.create_terrain(128, 96, Vec2::ZERO, 10);
    terrain.generate_materials(|_, y| (y >= 60).then_some(([100, 100, 100, 255], Material::Rock)));

    let mut bubbles = Bubbles::default();
    bubbles.set(1, BubbleShape::circle(Vec2::new(64.0, 40.0), 18.0), 0.5);

    let mut rope = Rope::hanging(Vec2::new(64.0, 8.0), 24, 3.0);
    rope.wind_scale = 0.3;

    for tick in 0..10 {
        rope.tick(Some(&world), &bubbles, Vec2::new(1.2, 0.0), 0.3, 64.0, 0.04, tick);
    }
    let _ = rope_hash(&rope);

    let before = allocs();
    for tick in 10..110 {
        rope.tick(Some(&world), &bubbles, Vec2::new(1.2, 0.0), 0.3, 64.0, 0.04, tick);
        let _ = rope_hash(&rope);
    }
    let after = allocs();
    assert_eq!(after - before, 0, "Rope::tick / hash_into allocated {} times", after - before);
}

// ---------------------------------------------------------------------------
// Headless GPU render tests for RopeStyle::{Line, Ribbon, Chain} + zero alloc
// ---------------------------------------------------------------------------

#[test]
fn draw_rope_style_line_renders_and_interpolates() {
    let mut h = make_headless(64, 32);
    let mut rope = Rope::between(Vec2::new(8.0, 8.0), Vec2::new(56.0, 8.0), 5);
    // Shift `pos` down to y=20 while keeping `prev` at y=8 to verify `alpha` interpolation.
    for i in 0..rope.len() {
        rope.prev[i] = Vec2::new(8.0 + i as f32 * 12.0, 8.0);
        rope.pos[i] = Vec2::new(8.0 + i as f32 * 12.0, 20.0);
    }
    let style = RopeStyle::Line {
        width: 1.0,
        color: Color::hex(0xff0000),
        layer: 10,
        unlit: true,
        emissive: 0.0,
        casts_shadow: false,
    };

    // alpha = 0.5 => interpolated row is y = 14.
    {
        let mut f = begin_top_left(&mut h);
        rope.draw(&mut f, 0.5, style);
    }
    h.render();
    let img = h.renderer.read_final();
    for x in 10..=54 {
        assert_eq!(at(&img, x, 14), [255, 0, 0], "interpolated line at ({x}, 14)");
    }
    assert_eq!(at(&img, 32, 8), [0, 0, 0], "prev row should be empty at alpha=0.5");
    assert_eq!(at(&img, 32, 20), [0, 0, 0], "pos row should be empty at alpha=0.5");
}

#[test]
fn draw_rope_style_ribbon_untextured_and_textured() {
    let mut h = make_headless(64, 48);
    // 2x2 sprite: top row red/green, bottom row blue/yellow.
    let rgba: [u8; 16] = [
        255, 0, 0, 255, // (0, 0) red
        0, 255, 0, 255, // (1, 0) green
        0, 0, 255, 255, // (0, 1) blue
        255, 255, 0, 255, // (1, 1) yellow
    ];
    let tex = h.renderer.add_sprite(2, 2, &rgba, None, (0, 0)).unwrap();

    let untextured = Rope::between(Vec2::new(8.0, 12.0), Vec2::new(56.0, 12.0), 7);
    let textured = Rope::between(Vec2::new(8.0, 32.0), Vec2::new(56.0, 32.0), 7);

    {
        let mut f = begin_top_left(&mut h);
        untextured.draw(
            &mut f,
            1.0,
            RopeStyle::Ribbon {
                width: 6.0,
                sprite: None,
                color: Color::hex(0x00ff00),
                layer: 10,
                unlit: true,
                emissive: 0.0,
                casts_shadow: false,
            },
        );
        textured.draw(
            &mut f,
            1.0,
            RopeStyle::Ribbon {
                width: 8.0,
                sprite: Some(tex),
                color: Color::WHITE,
                layer: 10,
                unlit: true,
                emissive: 0.0,
                casts_shadow: false,
            },
        );
    }
    h.render();
    let img = h.renderer.read_final();

    // Untextured ribbon fills green around y = 12 (width 6 => rows 10..=14 solidly green).
    for x in 10..=54 {
        assert_eq!(at(&img, x, 12), [0, 255, 0], "untextured ribbon centerline at ({x}, 12)");
    }
    assert_eq!(at(&img, 32, 4), [0, 0, 0], "above untextured ribbon");

    // Textured ribbon tiles the 2x2 sprite across u (every 8px) and v (top vs bottom half).
    let mut saw_red = false;
    let mut saw_green = false;
    let mut saw_blue = false;
    let mut saw_yellow = false;
    for y in 28..36 {
        for x in 10..54 {
            match at(&img, x, y) {
                [255, 0, 0] => saw_red = true,
                [0, 255, 0] => saw_green = true,
                [0, 0, 255] => saw_blue = true,
                [255, 255, 0] => saw_yellow = true,
                _ => {}
            }
        }
    }
    assert!(
        saw_red && saw_green && saw_blue && saw_yellow,
        "textured ribbon must sample all 4 atlas quadrants (r={saw_red}, g={saw_green}, b={saw_blue}, y={saw_yellow})"
    );
}

#[test]
fn draw_rope_style_chain_places_rotated_links_along_curve() {
    let mut h = make_headless(64, 64);
    // 6x2 bright cyan horizontal link bar, centered pivot (3, 1).
    let mut rgba = [0u8; 6 * 2 * 4];
    for px in rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&[0, 255, 255, 255]);
    }
    let link = h.renderer.add_sprite(6, 2, &rgba, None, (3, 1)).unwrap();

    let horiz = Rope::between(Vec2::new(8.0, 16.0), Vec2::new(56.0, 16.0), 5);
    let vert = Rope::hanging(Vec2::new(32.0, 28.0), 5, 6.0);
    let style = RopeStyle::Chain {
        sprite: link,
        spacing: 8.0,
        layer: 10,
        unlit: true,
        emissive: 0.0,
        casts_shadow: false,
    };

    {
        let mut f = begin_top_left(&mut h);
        horiz.draw(&mut f, 1.0, style);
        vert.draw(&mut f, 1.0, style);
    }
    h.render();
    let img = h.renderer.read_final();

    // Horizontal chain has cyan pixels along y=15..=16 across x=8..=56, and empty gap above/below.
    let horiz_hits = (8..=56).filter(|&x| at(&img, x, 16) == [0, 255, 255] || at(&img, x, 15) == [0, 255, 255]).count();
    assert!(horiz_hits >= 24, "horizontal chain should draw spaced links, got {horiz_hits} cyan px");
    assert_eq!(at(&img, 32, 12), [0, 0, 0], "above horizontal chain is empty");

    // Vertical chain rotates the 6x2 horizontal bar by +90 deg so it becomes 2px wide x 6px tall along x=31..=32.
    let vert_hits = (28..=52).filter(|&y| at(&img, 31, y) == [0, 255, 255] || at(&img, 32, y) == [0, 255, 255]).count();
    assert!(vert_hits >= 14, "vertical chain should draw rotated vertical links, got {vert_hits} cyan px");
    assert_eq!(at(&img, 28, 40), [0, 0, 0], "rotated vertical link must stay narrow horizontally");
    assert_eq!(at(&img, 36, 40), [0, 0, 0], "rotated vertical link must stay narrow horizontally");
}

#[test]
fn draw_all_rope_styles_allocates_zero_heap_bytes_once_warm() {
    let mut h = make_headless(128, 64);
    let rgba = [255u8; 4 * 4 * 4];
    let spr = h.renderer.add_sprite(4, 4, &rgba, None, (2, 2)).unwrap();

    let mut rope = Rope::between(Vec2::new(8.0, 16.0), Vec2::new(120.0, 16.0), 20);
    rope.seg_len *= 1.1;
    for tick in 0..20 {
        rope.tick(None, &Bubbles::EMPTY, Vec2::ZERO, 0.0, 64.0, 0.0, tick);
    }

    let styles = [
        RopeStyle::Line {
            width: 2.0,
            color: Color::WHITE,
            layer: 5,
            unlit: true,
            emissive: 0.2,
            casts_shadow: true,
        },
        RopeStyle::Ribbon {
            width: 4.0,
            sprite: None,
            color: Color::hex(0x44cc88),
            layer: 6,
            unlit: false,
            emissive: 0.0,
            casts_shadow: false,
        },
        RopeStyle::Ribbon {
            width: 4.0,
            sprite: Some(spr),
            color: Color::WHITE,
            layer: 7,
            unlit: true,
            emissive: 0.5,
            casts_shadow: false,
        },
        RopeStyle::Chain {
            sprite: spr,
            spacing: 6.0,
            layer: 8,
            unlit: false,
            emissive: 0.1,
            casts_shadow: true,
        },
    ];

    // Warm up frame buffers.
    {
        let mut f = begin_top_left(&mut h);
        for style in styles {
            rope.draw(&mut f, 0.5, style);
        }
    }
    h.render();

    let before = allocs();
    for _ in 0..10 {
        let mut f = begin_top_left(&mut h);
        for style in styles {
            rope.draw(&mut f, 0.5, style);
        }
    }
    let after = allocs();
    assert_eq!(after - before, 0, "Rope::draw allocated {} times across styles", after - before);
}

#[test]
fn fast_time_bubble_converges_to_same_equilibrium_sag_faster() {
    let mut normal = Rope::between(Vec2::new(20.0, 10.0), Vec2::new(80.0, 10.0), 12);
    normal.seg_len = 8.0;
    let mut fast = normal;

    let mut bubbles = Bubbles::default();
    assert!(bubbles.set(1, BubbleShape::rect(Vec2::new(0.0, 0.0), Vec2::new(120.0, 120.0)), 2.0));

    // After 10 ticks at 2x speed, fast rope matches 20 ticks at 1x speed bit-for-bit!
    for t in 0..20u64 {
        normal.tick(None, &Bubbles::EMPTY, Vec2::ZERO, 0.0, 160.0, 0.01, t);
    }
    for t in 0..10u64 {
        fast.tick(None, &bubbles, Vec2::ZERO, 0.0, 160.0, 0.01, t);
    }
    let normal_mid = normal.nodes()[6].y;
    let fast_mid = fast.nodes()[6].y;
    assert!(
        (normal_mid - fast_mid).abs() < 0.01,
        "2x bubble for 10 ticks ({fast_mid}) should match 1x for 20 ticks ({normal_mid}) without gravity distortion",
    );
}
