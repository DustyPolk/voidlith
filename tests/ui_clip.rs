//! Hardware UI Clip scissor regions on Pass 13 overlay (`Frame::ui_clip`, `Frame::ui_unclip`,
//! `Frame::with_ui_clip`).

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::font::Align;
use voidlith::gfx::frame::{MAX_UI_CLIPS, MAX_UI_CLIP_DEPTH};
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

fn headless(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig {
        virtual_size: (w, h),
        guard: 8,
        max_sprites: 512,
        max_overlay: 2048,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

fn solid_sprite(h: &mut Headless, w: u32, hgt: u32, rgba: [u8; 4]) -> Sprite {
    let px = rgba.repeat((w * hgt) as usize);
    h.renderer.add_sprite(w, hgt, &px, None, (0, 0)).unwrap()
}

fn pixel(w: u32, px: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [px[i], px[i + 1], px[i + 2], px[i + 3]]
}

#[test]
fn single_ui_clip_clips_sprite_and_text_box_at_exact_pixel_edges() {
    let mut h = headless(96, 64);
    let font = h.renderer.small_font();
    let red = solid_sprite(&mut h, 40, 30, [255, 0, 0, 255]);

    // First verify the unclipped text box extends past the clip rectangle we are about to test.
    {
        let mut f = h.renderer.begin_frame();
        f.ui_text_box(font, Vec2::new(50.0, 10.0), 42.0, Align::Left, "CLIPPING TEST ONE TWO THREE FOUR FIVE")
            .tint(Color::rgb8(0, 255, 0));
    }
    h.render();
    let (w, hgt, unclipped_px) = h.read_output();
    let mut green_outside_unclipped = 0u32;
    for y in 0..hgt {
        for x in 48..w {
            let in_box = (54..74).contains(&x) && (12..24).contains(&y);
            if !in_box && pixel(w, &unclipped_px, x, y)[1] > 180 {
                green_outside_unclipped += 1;
            }
        }
    }
    assert!(
        green_outside_unclipped > 20,
        "unclipped ui_text_box should spill outside [54..74, 12..24], got {green_outside_unclipped} px"
    );

    // Now clip both the red sprite and the green text box at exact virtual pixel boundaries.
    {
        let mut f = h.renderer.begin_frame();
        f.ui_clip(Vec2::new(20.0, 16.0), Vec2::new(18.0, 14.0));
        f.ui_sprite(red, Vec2::new(10.0, 10.0));
        f.ui_unclip();

        f.with_ui_clip(Vec2::new(54.0, 12.0), Vec2::new(20.0, 12.0), |f| {
            f.ui_text_box(font, Vec2::new(50.0, 10.0), 42.0, Align::Left, "CLIPPING TEST ONE TWO THREE FOUR FIVE")
                .tint(Color::rgb8(0, 255, 0));
        });
    }
    h.render();
    let (w, hgt, px) = h.read_output();
    assert_eq!((w, hgt), (96, 64));

    // Left half: exact pixel edge check for the clipped red sprite.
    for y in 0..hgt {
        for x in 0..48 {
            let p = pixel(w, &px, x, y);
            let inside = (20..38).contains(&x) && (16..30).contains(&y);
            if inside {
                assert!(p[0] > 200 && p[1] < 10 && p[2] < 10, "expected red at ({x}, {y}), got {p:?}");
            } else {
                assert!(p[0] == 0 && p[1] == 0 && p[2] == 0, "expected black outside sprite clip at ({x}, {y}), got {p:?}");
            }
        }
    }

    // Right half: clipped text box has lit green pixels inside [54..74, 12..24] and zero outside.
    let mut green_inside = 0u32;
    let mut green_outside = 0u32;
    for y in 0..hgt {
        for x in 48..w {
            let p = pixel(w, &px, x, y);
            let inside = (54..74).contains(&x) && (12..24).contains(&y);
            if p[1] > 180 {
                if inside {
                    green_inside += 1;
                } else {
                    green_outside += 1;
                }
            }
        }
    }
    assert!(green_inside > 10, "expected visible clipped text inside [54..74, 12..24], got {green_inside} px");
    assert_eq!(green_outside, 0, "text leaked outside UI Clip rectangle");
}

#[test]
fn nested_with_ui_clip_intersects_and_disjoint_hides_inner_content() {
    let mut h = headless(96, 64);
    let blue = solid_sprite(&mut h, 96, 64, [0, 80, 255, 255]);
    let yellow = solid_sprite(&mut h, 96, 64, [255, 255, 0, 255]);
    let green = solid_sprite(&mut h, 16, 16, [0, 255, 0, 255]);

    fn draw_helper(f: &mut Frame, sprite: Sprite, pos: Vec2) {
        f.ui_sprite(sprite, pos);
    }

    let returned = {
        let mut f = h.renderer.begin_frame();
        f.with_ui_clip(Vec2::new(10.0, 10.0), Vec2::new(40.0, 30.0), |f| {
            // Inner clip intersects [10..50, 10..40] with [25..65, 20..50] => [25..50, 20..40].
            let v = f.with_ui_clip(Vec2::new(25.0, 20.0), Vec2::new(40.0, 30.0), |f| {
                draw_helper(f, blue, Vec2::ZERO);
                // Disjoint child clip: [60..80, 10..30] has empty intersection with [25..50, 20..40].
                f.with_ui_clip(Vec2::new(60.0, 10.0), Vec2::new(20.0, 20.0), |f| {
                    f.ui_sprite(yellow, Vec2::ZERO);
                });
                42usize
            });
            // After inner clip pops, outer [10..50, 10..40] is restored.
            // Drawing a 16x16 green sprite at (4, 12) should show only [10..20, 12..28].
            f.ui_sprite(green, Vec2::new(4.0, 12.0));
            v
        })
    };
    assert_eq!(returned, 42);

    h.render();
    let (w, hgt, px) = h.read_output();

    for y in 0..hgt {
        for x in 0..w {
            let p = pixel(w, &px, x, y);
            let in_blue = (25..50).contains(&x) && (20..40).contains(&y);
            let in_green = (10..20).contains(&x) && (12..28).contains(&y);
            if in_green {
                assert!(p[1] > 200 && p[0] < 10, "expected green at ({x}, {y}), got {p:?}");
            } else if in_blue {
                assert!(p[2] > 200 && p[0] < 10, "expected blue intersection at ({x}, {y}), got {p:?}");
            } else {
                assert!(p[0] == 0 && p[1] == 0 && p[2] == 0, "expected black outside nested clips at ({x}, {y}), got {p:?}");
            }
        }
    }
}

#[test]
fn edge_case_clips_clamp_safely_without_panicking_or_validation_errors() {
    let mut h = headless(96, 64);
    let red = solid_sprite(&mut h, 30, 30, [255, 0, 0, 255]);
    let green = solid_sprite(&mut h, 40, 40, [0, 255, 0, 255]);
    let blue = solid_sprite(&mut h, 96, 64, [0, 0, 255, 255]);

    {
        let mut f = h.renderer.begin_frame();
        // Unbalanced unclip at depth 0 is a safe no-op.
        f.ui_unclip();

        // Negative origin overlapping screen => clamps to [0..14, 0..10].
        f.with_ui_clip(Vec2::new(-10.0, -8.0), Vec2::new(24.0, 18.0), |f| {
            f.ui_sprite(red, Vec2::ZERO);
        });

        // Right/bottom overhang => clamps to [80..96, 50..64].
        f.with_ui_clip(Vec2::new(80.0, 50.0), Vec2::new(40.0, 40.0), |f| {
            f.ui_sprite(green, Vec2::new(70.0, 40.0));
        });

        // Degenerate, offscreen, non-positive, NaN, Inf, and huge-overflow clips all hide inner draws safely.
        let empty_cases = [
            (Vec2::new(-50.0, 0.0), Vec2::new(20.0, 20.0)),
            (Vec2::new(100.0, 0.0), Vec2::new(20.0, 20.0)),
            (Vec2::new(0.0, 64.0), Vec2::new(20.0, 20.0)),
            (Vec2::new(10.0, 10.0), Vec2::new(0.0, 20.0)),
            (Vec2::new(10.0, 10.0), Vec2::new(20.0, 0.0)),
            (Vec2::new(10.0, 10.0), Vec2::new(-10.0, 20.0)),
            (Vec2::new(f32::NAN, 10.0), Vec2::new(20.0, 20.0)),
            (Vec2::new(10.0, 10.0), Vec2::new(20.0, f32::NAN)),
            (Vec2::new(f32::INFINITY, 0.0), Vec2::new(20.0, 20.0)),
            (Vec2::new(f32::NEG_INFINITY, 0.0), Vec2::new(20.0, 20.0)),
            (Vec2::new(0.0, 0.0), Vec2::new(f32::INFINITY, 20.0)),
            (Vec2::new(f32::MAX, 0.0), Vec2::new(f32::MAX, 20.0)),
        ];
        for (min, size) in empty_cases {
            f.with_ui_clip(min, size, |f| {
                f.ui_sprite(blue, Vec2::ZERO);
            });
        }
    }
    h.render();
    let (w, hgt, px) = h.read_output();

    for y in 0..hgt {
        for x in 0..w {
            let p = pixel(w, &px, x, y);
            let in_red = x < 14 && y < 10;
            let in_green = x >= 80 && y >= 50;
            if in_red {
                assert!(p[0] > 200 && p[1] < 10 && p[2] < 10, "expected clamped red at ({x}, {y}), got {p:?}");
            } else if in_green {
                assert!(p[1] > 200 && p[0] < 10 && p[2] < 10, "expected clamped green at ({x}, {y}), got {p:?}");
            } else {
                assert!(p[0] == 0 && p[1] == 0 && p[2] == 0, "expected black outside clamped regions at ({x}, {y}), got {p:?}");
            }
        }
    }

    // Leaving a ui_clip unclosed still clips trailing sprites this frame and resets cleanly next frame.
    {
        let mut f = h.renderer.begin_frame();
        f.ui_clip(Vec2::new(4.0, 4.0), Vec2::new(8.0, 8.0));
        f.ui_sprite(red, Vec2::ZERO);
    }
    h.render();
    let (w, _, px) = h.read_output();
    assert!(pixel(w, &px, 6, 6)[0] > 200);
    assert_eq!(pixel(w, &px, 16, 16)[0], 0);

    {
        let mut f = h.renderer.begin_frame();
        f.ui_sprite(red, Vec2::ZERO);
    }
    h.render();
    let (w, _, px) = h.read_output();
    assert!(pixel(w, &px, 16, 16)[0] > 200, "clip stack must reset cleanly at begin_frame");
}

#[test]
fn unclipped_overlay_sprites_before_between_and_after_clips_render_fullscreen() {
    let mut h = headless(96, 64);
    let red = solid_sprite(&mut h, 8, 8, [255, 0, 0, 255]);
    let green = solid_sprite(&mut h, 32, 32, [0, 255, 0, 255]);
    let blue = solid_sprite(&mut h, 8, 8, [0, 120, 255, 255]);
    let yellow = solid_sprite(&mut h, 32, 32, [255, 255, 0, 255]);
    let magenta = solid_sprite(&mut h, 8, 8, [255, 0, 255, 255]);

    {
        let mut f = h.renderer.begin_frame();
        // Before any clip.
        f.ui_sprite(red, Vec2::new(2.0, 2.0));
        // First clip: [30..42, 20..32].
        f.with_ui_clip(Vec2::new(30.0, 20.0), Vec2::new(12.0, 12.0), |f| {
            f.ui_sprite(green, Vec2::new(20.0, 10.0));
        });
        // Between clips (unclipped full screen).
        f.ui_sprite(blue, Vec2::new(84.0, 2.0));
        // Second clip: [50..60, 40..50].
        f.with_ui_clip(Vec2::new(50.0, 40.0), Vec2::new(10.0, 10.0), |f| {
            f.ui_sprite(yellow, Vec2::new(45.0, 35.0));
        });
        // After all clips (trailing unclipped run finalized before Pass 13).
        f.ui_sprite(magenta, Vec2::new(2.0, 52.0));
    }
    h.render();
    let (w, hgt, px) = h.read_output();

    for y in 0..hgt {
        for x in 0..w {
            let p = pixel(w, &px, x, y);
            let in_red = (2..10).contains(&x) && (2..10).contains(&y);
            let in_green = (30..42).contains(&x) && (20..32).contains(&y);
            let in_blue = (84..92).contains(&x) && (2..10).contains(&y);
            let in_yellow = (50..60).contains(&x) && (40..50).contains(&y);
            let in_magenta = (2..10).contains(&x) && (52..60).contains(&y);

            if in_red {
                assert!(p[0] > 200 && p[1] < 10 && p[2] < 10, "expected red at ({x}, {y}), got {p:?}");
            } else if in_green {
                assert!(p[1] > 200 && p[0] < 10 && p[2] < 10, "expected clipped green at ({x}, {y}), got {p:?}");
            } else if in_blue {
                assert!(p[2] > 200 && p[0] < 10, "expected blue at ({x}, {y}), got {p:?}");
            } else if in_yellow {
                assert!(p[0] > 200 && p[1] > 200 && p[2] < 10, "expected clipped yellow at ({x}, {y}), got {p:?}");
            } else if in_magenta {
                assert!(p[0] > 200 && p[1] < 10 && p[2] > 200, "expected trailing magenta at ({x}, {y}), got {p:?}");
            } else {
                assert!(p[0] == 0 && p[1] == 0 && p[2] == 0, "expected black at ({x}, {y}), got {p:?}");
            }
        }
    }
}

#[test]
fn exceeding_max_ui_clips_and_depth_counts_dropped_safely() {
    let mut h = headless(96, 64);
    let white = solid_sprite(&mut h, 96, 64, [255, 255, 255, 255]);

    // 1. Exceed MAX_UI_CLIP_DEPTH: overflow pushes count as dropped and unwind cleanly without
    // popping the depth-8 clip early.
    {
        let mut f = h.renderer.begin_frame();
        for d in 0..MAX_UI_CLIP_DEPTH {
            let inset = d as f32 * 2.0;
            f.ui_clip(Vec2::splat(inset), Vec2::new(96.0 - inset * 2.0, 64.0 - inset * 2.0));
        }
        // Depth 8 active rect is [14..82, 14..50]. Push 4 overflow clips and unclip them.
        for _ in 0..4 {
            f.ui_clip(Vec2::new(40.0, 20.0), Vec2::new(8.0, 8.0));
        }
        for _ in 0..4 {
            f.ui_unclip();
        }
        // Depth 8 clip must still be active!
        f.ui_sprite(white, Vec2::ZERO);
        for _ in 0..MAX_UI_CLIP_DEPTH {
            f.ui_unclip();
        }
    }
    assert_eq!(h.renderer.dropped(), 4, "4 pushes past MAX_UI_CLIP_DEPTH must increment dropped by 4");
    h.render();
    let (w, _, px) = h.read_output();
    assert!(pixel(w, &px, 20, 20)[0] > 200, "inside depth-8 clip should draw");
    assert_eq!(pixel(w, &px, 13, 20)[0], 0, "depth-8 clip must still be active after unwinding overflow pushes");

    // 2. Exceed MAX_UI_CLIPS: runs past capacity are dropped and counted without panicking.
    let overflow_runs = 20usize;
    {
        let mut f = h.renderer.begin_frame();
        for i in 0..(MAX_UI_CLIPS + overflow_runs) {
            let x = (i % 80) as f32;
            f.with_ui_clip(Vec2::new(x, 4.0), Vec2::new(4.0, 4.0), |f| {
                f.ui_sprite(Sprite::WHITE, Vec2::new(x, 4.0));
            });
        }
    }
    h.render();
    assert_eq!(h.renderer.dropped(), overflow_runs as u32, "runs past MAX_UI_CLIPS must increment dropped");

    // 3. Empty/off-screen clip runs do not consume MAX_UI_CLIPS slots or increment dropped.
    {
        let mut f = h.renderer.begin_frame();
        for _ in 0..(MAX_UI_CLIPS + 32) {
            f.with_ui_clip(Vec2::new(200.0, 200.0), Vec2::new(10.0, 10.0), |f| {
                f.ui_sprite(Sprite::WHITE, Vec2::ZERO);
            });
        }
        f.with_ui_clip(Vec2::new(4.0, 4.0), Vec2::new(8.0, 8.0), |f| {
            f.ui_sprite(white, Vec2::ZERO);
        });
    }
    h.render();
    assert_eq!(h.renderer.dropped(), 0, "empty clip runs must not consume MAX_UI_CLIPS slots");
    let (w, _, px) = h.read_output();
    assert!(pixel(w, &px, 6, 6)[0] > 200, "visible clip after empty runs must still draw");
}

#[test]
fn zero_heap_allocations_during_steady_state_clipped_overlay_recording() {
    let mut h = headless(160, 90);
    let font = h.renderer.small_font();
    let panel_sprite = solid_sprite(&mut h, 24, 24, [180, 200, 220, 255]);

    let record = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.ui_sprite(panel_sprite, Vec2::new(2.0, 2.0));
        f.with_ui_clip(Vec2::new(10.0, 10.0), Vec2::new(80.0, 50.0), |f| {
            f.ui_sprite(panel_sprite, Vec2::new(12.0, 12.0)).tint(Color::hex(0xffaa44));
            f.ui_text(Vec2::new(14.0, 14.0), "CLIPPED HUD", Color::WHITE);
            f.with_ui_clip(Vec2::new(20.0, 20.0), Vec2::new(40.0, 24.0), |f| {
                f.ui_text_box(font, Vec2::new(18.0, 18.0), 60.0, Align::Left, "Nested hardware UI Clip box");
            });
            // Disjoint and non-finite edge cases stay allocation-free too.
            f.with_ui_clip(Vec2::new(120.0, 10.0), Vec2::new(10.0, 10.0), |f| {
                f.ui_sprite(panel_sprite, Vec2::new(120.0, 10.0));
            });
            f.with_ui_clip(Vec2::new(f32::NAN, 0.0), Vec2::new(10.0, 10.0), |f| {
                f.ui_sprite(panel_sprite, Vec2::ZERO);
            });
        });
        // Unclipped trailing draw.
        f.ui_sprite(panel_sprite, Vec2::new(130.0, 60.0));
    };

    // Warm-up frame + render.
    record(&mut h.renderer);
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..10 {
        record(&mut h.renderer);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "clipped overlay recording allocated {} times", after - before);
}
