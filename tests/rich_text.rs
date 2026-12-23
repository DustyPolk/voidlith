//! Rich Text markup, inline icons, full-text-wrapped typewriter `.reveal()`, and zero-allocation
//! recording.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::font::Align;
use voidlith::gfx::rich_text::{MAX_TEXT_ICONS, RichTextStyle};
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

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig {
        virtual_size: (w, h),
        guard: 8,
        max_sprites: 2048,
        max_overlay: 2048,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

/// Registers a solid `w x h` coloured sprite as an inline icon and returns its `Sprite`.
fn make_icon(h: &mut Headless, name: &str, w: u32, hgt: u32, rgba: [u8; 4], pivot: (i32, i32)) -> Sprite {
    let mut px = vec![0u8; (w * hgt * 4) as usize];
    for c in px.as_chunks_mut::<4>().0 {
        c.copy_from_slice(&rgba);
    }
    let sprite = h.renderer.sprite_from_rgba(w, hgt, &px, pivot);
    h.renderer.register_icon(name, sprite).unwrap();
    sprite
}

/// Returns the `(x, y)` coordinates of all non-black pixels in an RGBA buffer.
fn lit_pixels(w: u32, hgt: u32, px: &[u8]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for y in 0..hgt {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            if px[i] > 16 || px[i + 1] > 16 || px[i + 2] > 16 {
                out.push((x, y));
            }
        }
    }
    out
}

#[test]
fn measure_rich_text_strips_tags_counts_icons_escapes_and_malformed() {
    let mut h = renderer(128, 64);
    let font = h.renderer.small_font();
    make_icon(&mut h, "gem", 7, 7, [40, 220, 255, 255], (0, 0));

    // Stripped colour / wave / shake tags measure identically to plain text.
    let plain = h.renderer.font(font).measure("Hello world", Some(120.0));
    let rich = h.renderer.measure_rich_text(font, 120.0, "{color:#ff4040}Hello{/} {wave}{shake}world{/}{/}");
    assert_eq!(rich.size, plain);
    assert_eq!(rich.visible_chars, 11);
    assert_eq!(rich.lines, 1);

    // Inline icon counts as 1 visible char and contributes its sprite width (+ inter-glyph gap before following glyphs).
    let with_icon = h.renderer.measure_rich_text(font, 120.0, "A{icon:gem}B");
    let a_adv = h.renderer.font(font).glyph('A').advance as f32;
    let b_w = h.renderer.font(font).glyph('B').width as f32;
    // A advances by a_adv, gem is 7px wide + 1px gap = 8px advance, B ends at b_w.
    assert_eq!(with_icon.visible_chars, 3);
    assert_eq!(with_icon.lines, 1);
    assert_eq!(with_icon.size.x, a_adv + 7.0 + 1.0 + b_w);

    // Escaped braces `{{` and `}}` count as 1 literal brace each.
    let escaped = h.renderer.measure_rich_text(font, 120.0, "{{hi}}");
    assert_eq!(escaped.visible_chars, 4);
    assert_eq!(escaped.size, h.renderer.font(font).measure("{hi}", Some(120.0)));

    // Malformed, unrecognized, unclosed, and unregistered-icon tags are rendered literally without panicking.
    for literal in ["{color:#zz}", "{foo}", "{color:#ff0000", "{wave:abc}", "{shake:nope}", "{icon:unknown}"] {
        let got = h.renderer.measure_rich_text(font, 200.0, literal);
        assert_eq!(got.visible_chars, literal.chars().count(), "{literal:?}");
        assert_eq!(got.size, h.renderer.font(font).measure(literal, Some(200.0)), "{literal:?}");
    }

    // Non-finite wave/shake parameters fall back cleanly to defaults (still parsed as valid tags, 0 width).
    let non_finite = h.renderer.measure_rich_text(font, 120.0, "{wave:NaN,inf,-inf}{shake:NaN}OK{/}{/}");
    assert_eq!(non_finite.visible_chars, 2);
    assert_eq!(non_finite.size, h.renderer.font(font).measure("OK", Some(120.0)));

    // Wrapping matches `Font::measure`, and width <= 0 or NaN breaks only on `\n`.
    let wrapped_text = "{c:#80ff80}the quick{/} {wave}brown fox{/}";
    let expected_wrap = h.renderer.font(font).measure("the quick brown fox", Some(40.0));
    let got_wrap = h.renderer.measure_rich_text(font, 40.0, wrapped_text);
    assert_eq!(got_wrap.size, expected_wrap);
    assert_eq!(got_wrap.lines, 2);
    assert_eq!(got_wrap.visible_chars, "the quick brown fox".len());

    let no_wrap_zero = h.renderer.measure_rich_text(font, 0.0, "one two three\nfour");
    assert_eq!(no_wrap_zero.lines, 2);
    assert_eq!(no_wrap_zero.visible_chars, "one two threefour".len());
    let no_wrap_nan = h.renderer.measure_rich_text(font, f32::NAN, "one two three\nfour");
    assert_eq!(no_wrap_nan, no_wrap_zero);
}

#[test]
fn icon_registry_validates_capacity_updates_and_clear() {
    let mut h = renderer(64, 36);
    assert!(h.renderer.register_icon("", Sprite::WHITE).is_err(), "empty name rejected");
    assert!(h.renderer.register_icon(&"a".repeat(33), Sprite::WHITE).is_err(), ">32 bytes rejected");
    assert!(h.renderer.register_icon("ghost", Sprite(9999)).is_err(), "unknown sprite rejected");

    for i in 0..MAX_TEXT_ICONS {
        h.renderer.register_icon(&format!("icon_{i}"), Sprite::WHITE).unwrap();
    }
    assert!(h.renderer.register_icon("overflow", Sprite::WHITE).is_err(), "65th icon rejected");
    // Updating an existing icon succeeds even when the table is full.
    h.renderer.register_icon("icon_0", Sprite::MISSING).unwrap();

    h.renderer.clear_icons();
    h.renderer.register_icon("fresh", Sprite::WHITE).unwrap();
}

#[test]
fn typewriter_reveal_preserves_exact_glyph_positions_without_line_jump() {
    let mut h = renderer(96, 48);
    let font = h.renderer.small_font();
    let text = "Hello {color:#ff8040}wonderful{/} world";
    let box_width = 48.0;

    // Verify for Left, Center, and Right alignment that every pixel drawn at partial reveal `n`
    // matches the exact pixel at full reveal (proving zero horizontal shift and zero mid-word line jump).
    for align in [Align::Left, Align::Center, Align::Right] {
        let render_with = |h: &mut Headless, reveal: Option<usize>| {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 24.0));
            let mut style = RichTextStyle::new().unlit();
            style.reveal = reveal;
            f.rich_text_box(font, Vec2::new(8.0, 6.0), box_width, align, text, style);
            h.render();
            h.renderer.read_final()
        };

        let (w, hgt, full_px) = render_with(&mut h, None);
        let full_lit = lit_pixels(w, hgt, &full_px);
        assert!(!full_lit.is_empty());

        // Mid-word reveal values (e.g. "Hello won" before "wonderful" finishes): every lit pixel
        // must match the exact same `(x, y)` and RGBA colour in the fully revealed frame!
        let mut prev_count = 0usize;
        for reveal in [0, 3, 6, 8, 10, 15, 21] {
            let (_, _, part_px) = render_with(&mut h, Some(reveal));
            let part_lit = lit_pixels(w, hgt, &part_px);
            if reveal == 0 {
                assert!(part_lit.is_empty());
            } else {
                assert!(part_lit.len() >= prev_count, "align={align:?} reveal={reveal} shrank");
            }
            for &(x, y) in &part_lit {
                let i = ((y * w + x) * 4) as usize;
                assert_eq!(
                    &part_px[i..i + 4],
                    &full_px[i..i + 4],
                    "align={align:?} reveal={reveal} pixel ({x},{y}) differed from full reveal (line jump or alignment drift!)"
                );
            }
            prev_count = part_lit.len();
        }
        assert_eq!(prev_count, full_lit.len(), "full visible_chars reveal must match reveal=None");
    }
}

#[test]
fn nested_color_tags_tint_only_enclosed_glyphs_and_restore_outer_color() {
    let mut h = renderer(80, 32);
    let font = h.renderer.small_font();

    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(40.0, 16.0));
    // Base white, outer red, inner blue, then pop inner (back to red), then pop outer (back to white).
    f.rich_text_box(font, Vec2::new(4.0, 8.0), 72.0, Align::Left, "H{color:#ff0000}H{c:#0000ff}H{/}H{/}H", RichTextStyle::new().unlit());
    h.render();
    let (w, _, px) = h.renderer.read_final();
    let at = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        (px[i], px[i + 1], px[i + 2])
    };
    // In `small_font`, 'H' is 4px wide with 5px advance and top-left pixel (0, 0) is opaque.
    let c0 = at(4, 8);
    let c1 = at(9, 8);
    let c2 = at(14, 8);
    let c3 = at(19, 8);
    let c4 = at(24, 8);
    assert!(c0.0 > 200 && c0.1 > 200 && c0.2 > 200, "glyph 0 should be white: {c0:?}");
    assert!(c1.0 > 200 && c1.1 < 40 && c1.2 < 40, "glyph 1 should be red: {c1:?}");
    assert!(c2.0 < 40 && c2.1 < 40 && c2.2 > 200, "glyph 2 should be blue: {c2:?}");
    assert!(c3.0 > 200 && c3.1 < 40 && c3.2 < 40, "glyph 3 should restore red: {c3:?}");
    assert!(c4.0 > 200 && c4.1 > 200 && c4.2 > 200, "glyph 4 should restore white: {c4:?}");
}

#[test]
fn wave_shifts_vertically_across_time_and_shake_is_tick_locked() {
    let mut h = renderer(80, 40);
    let font = h.renderer.small_font();

    // `{wave}`: measure average lit Y of a single glyph across two distinct times.
    let avg_y = |h: &mut Headless, tick: u64, text: &str, style: RichTextStyle| -> f32 {
        h.renderer.set_time(tick, 0.0, 60.0);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(40.0, 20.0));
        f.rich_text_box(font, Vec2::new(16.0, 16.0), 60.0, Align::Left, text, style);
        h.render();
        let (w, hgt, px) = h.renderer.read_final();
        let pts = lit_pixels(w, hgt, &px);
        assert!(!pts.is_empty());
        pts.iter().map(|&(_, y)| y as f32).sum::<f32>() / pts.len() as f32
    };

    // Wave with amp=3.0, freq=0.0, speed=6.0: at t=0 sin(0)=0; at tick=15 (t=0.25) sin(1.5)~1.0 -> +3px.
    let y_t0 = avg_y(&mut h, 0, "{wave:3.0,0.0,6.0}H{/}", RichTextStyle::new().unlit());
    let y_t15 = avg_y(&mut h, 15, "{wave:3.0,0.0,6.0}H{/}", RichTextStyle::new().unlit());
    assert!((y_t15 - y_t0 - 3.0).abs() < 0.01, "expected +3px whole-pixel wave shift, got {} -> {}", y_t0, y_t15);

    // wave_scale(0.0) freezes wave completely.
    let y_scaled0 = avg_y(&mut h, 15, "{wave:3.0,0.0,6.0}H{/}", RichTextStyle::new().unlit().wave_scale(0.0));
    assert!((y_scaled0 - y_t0).abs() < 0.01, "wave_scale(0) should produce zero vertical shift");

    // `{shake}`: deterministic and frozen when `tick` does not advance, changes when `tick` advances.
    let capture_shake = |h: &mut Headless, tick: u64, alpha: f32, scale: f32| {
        h.renderer.set_time(tick, alpha, 60.0);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(40.0, 20.0));
        f.rich_text_box(font, Vec2::new(12.0, 16.0), 60.0, Align::Left, "{shake:2.0}HELLO{/}", RichTextStyle::new().unlit().shake_scale(scale));
        h.render();
        h.renderer.read_final().2
    };

    let t10_a = capture_shake(&mut h, 10, 0.0, 1.0);
    let t10_b = capture_shake(&mut h, 10, 0.75, 1.0);
    assert_eq!(t10_a, t10_b, "shake must freeze identically when tick does not advance (e.g. hit-stop)");

    let mut moved = false;
    for next_tick in 11..20 {
        if capture_shake(&mut h, next_tick, 0.0, 1.0) != t10_a {
            moved = true;
            break;
        }
    }
    assert!(moved, "shake must jitter deterministically when tick advances");

    // shake_scale(0.0) stays identical across ticks.
    assert_eq!(capture_shake(&mut h, 10, 0.0, 0.0), capture_shake(&mut h, 42, 0.0, 0.0));
}

#[test]
fn inline_icon_renders_in_true_color_in_world_and_ui_overlay() {
    let mut h = renderer(80, 32);
    let font = h.renderer.small_font();
    // Bright green 4x4 icon with centered pivot (2, 2) to also verify pivot compensation.
    make_icon(&mut h, "leaf", 4, 4, [0, 255, 0, 255], (2, 2));

    // 1. World `rich_text_box` inside red `{color:#ff0000}`: text is red, icon stays true green!
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(40.0, 16.0));
        f.rich_text_box(font, Vec2::new(8.0, 10.0), 64.0, Align::Left, "{color:#ff0000}H{icon:leaf}H{/}", RichTextStyle::new().unlit());
        h.render();
        let (w, hgt, px) = h.renderer.read_final();
        let mut red_pixels = 0usize;
        let mut green_pixels = 0usize;
        for y in 0..hgt {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let (r, g, b) = (px[i], px[i + 1], px[i + 2]);
                if r > 200 && g < 40 && b < 40 {
                    red_pixels += 1;
                }
                if g > 200 && r < 40 && b < 40 {
                    green_pixels += 1;
                }
            }
        }
        assert!(red_pixels >= 10, "expected red 'H' glyphs in world, got {red_pixels}");
        assert_eq!(green_pixels, 16, "expected 4x4 true-green icon in world, got {green_pixels}");
    }

    // 2. Overlay `ui_rich_text_box` read through `Headless::read_output`: text is blue, icon stays true green!
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(40.0, 16.0));
        f.ui_rich_text_box(font, Vec2::new(8.0, 10.0), 64.0, Align::Left, "{color:#0000ff}H{icon:leaf}H{/}", RichTextStyle::new());
        h.render();
        let (w, hgt, px) = h.read_output();
        let mut blue_pixels = 0usize;
        let mut green_pixels = 0usize;
        for y in 0..hgt {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let (r, g, b) = (px[i], px[i + 1], px[i + 2]);
                if b > 200 && r < 40 && g < 40 {
                    blue_pixels += 1;
                }
                if g > 200 && r < 40 && b < 40 {
                    green_pixels += 1;
                }
            }
        }
        assert!(blue_pixels >= 10, "expected blue 'H' glyphs on UI overlay, got {blue_pixels}");
        assert_eq!(green_pixels, 16, "expected 4x4 true-green icon on UI overlay, got {green_pixels}");
    }

    // 3. Inline icon participates in `{wave}` and `.reveal(n)`.
    {
        h.renderer.set_time(15, 0.0, 60.0);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(40.0, 16.0));
        // reveal(1) reveals only 'H', hiding `{icon:leaf}`; reveal(2) reveals 'H' + `{icon:leaf}`.
        f.rich_text_box(
            font,
            Vec2::new(8.0, 10.0),
            64.0,
            Align::Left,
            "H{wave:3.0,0.0,6.0}{icon:leaf}{/wave}",
            RichTextStyle::new().unlit().reveal(1),
        );
        h.render();
        let (w, hgt, px1) = h.renderer.read_final();
        let green1 = (0..w * hgt).filter(|&p| px1[(p * 4 + 1) as usize] > 200 && px1[(p * 4) as usize] < 40).count();
        assert_eq!(green1, 0, "icon at index 1 must stay hidden at reveal(1)");

        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(40.0, 16.0));
        f.rich_text_box(
            font,
            Vec2::new(8.0, 10.0),
            64.0,
            Align::Left,
            "H{wave:3.0,0.0,6.0}{icon:leaf}{/wave}",
            RichTextStyle::new().unlit().reveal(2),
        );
        h.render();
        let (w, hgt, px2) = h.renderer.read_final();
        let px2 = &px2;
        let green_ys: Vec<u32> = (0..hgt)
            .flat_map(|y| {
                (0..w).filter_map(move |x| {
                    let i = ((y * w + x) * 4) as usize;
                    (px2[i + 1] > 200 && px2[i] < 40 && px2[i + 2] < 40).then_some(y)
                })
            })
            .collect();
        assert_eq!(green_ys.len(), 16, "icon at index 1 must appear at reveal(2)");
        // Base top=10 + ((8 - 4)/2)=2 -> y=12..16; with +3px wave shift -> y=15..19.
        assert_eq!(*green_ys.iter().min().unwrap(), 15, "icon must shift +3px vertically with active wave");
    }
}

#[test]
fn recording_rich_text_allocates_zero_heap_bytes() {
    let mut h = renderer(160, 90);
    let font = h.renderer.small_font();
    make_icon(&mut h, "coin", 6, 6, [255, 220, 40, 255], (0, 0));

    let sample = "{color:#ff6060}Warning!{/} Collect {wave:2.0,0.5,6.0}10 {icon:coin}{/} {shake:1.5}now{/} {{ok}} {bad} {unclosed";
    let record = |r: &mut Renderer, tick: u64| {
        r.set_time(tick, 0.25, 60.0);
        let _m = r.measure_rich_text(font, 100.0, sample);
        let mut f = r.begin_frame();
        f.camera(Vec2::new(80.0, 45.0));
        f.rich_text_box(
            font,
            Vec2::new(8.0, 8.0),
            100.0,
            Align::Center,
            sample,
            RichTextStyle::new().outline(Color::BLACK).layer(10).unlit().reveal(24),
        );
        f.ui_rich_text_box(font, Vec2::new(8.0, 44.0), 100.0, Align::Left, sample, RichTextStyle::new().color(Color::hex(0xd0e8ff)));
    };

    // Warm-up
    record(&mut h.renderer, 0);
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for tick in 1..20 {
        record(&mut h.renderer, tick);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "rich_text_box / ui_rich_text_box / measure_rich_text allocated {} times", after - before);

    // Extreme finite shake/wave amplitudes and NaN colours must never panic or poison FX cache.
    {
        h.renderer.set_time(7, 0.0, 60.0);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(80.0, 45.0));
        let extreme = "{shake:1e20}A{/}{wave:1e30,1e30,1e30}B{/}";
        let style = RichTextStyle::new()
            .color(Color::linear(f32::NAN, f32::INFINITY, -2.0))
            .outline(Color::linear(0.0, f32::NAN, 1.0))
            .wave_scale(1e20)
            .shake_scale(1e20);
        f.rich_text_box(font, Vec2::new(8.0, 8.0), 100.0, Align::Left, extreme, style);
        f.ui_rich_text_box(font, Vec2::new(8.0, 24.0), 100.0, Align::Left, extreme, style);
    }
    h.render();
}
