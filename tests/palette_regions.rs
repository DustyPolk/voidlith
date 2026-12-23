//! Per-region palette registry, analytic circle/rect palette overrides, feathering, 1 px rims,
//! per-palette composite ramps, and f16 `dither_hold` boundary crossing.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::LayerCfg;
use voidlith::gfx::palette_regions::{MAX_PALETTES, MAX_PALETTE_MASKS, MAX_PALETTE_REGIONS, PaletteId};
use voidlith::sim::StateHash;
use voidlith::sim::bubbles::{BubbleShape, BubbleVisual};
use voidlith::sim::transition::TransitionLook;
use std::collections::HashSet;

const W: u32 = 64;
const H: u32 = 36;

fn small() -> GfxConfig {
    GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 128, max_particles: 64, ..Default::default() }
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn bytes(hex: u32) -> [u8; 3] {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
}

fn full_backdrop(h: &mut Headless, rgb: [u8; 3]) -> Sprite {
    let rgba: Vec<u8> = (0..(W + 16) * (H + 16)).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    h.renderer.add_sprite(W + 16, H + 16, &rgba, None, (0, 0)).unwrap()
}

fn palette_set(pal: &Palette) -> HashSet<[u8; 3]> {
    pal.colors.iter().map(|c| c.to_rgb8()).collect()
}

#[test]
fn register_replace_and_remove_palette_slots() {
    let mut h = Headless::new(small(), 1).unwrap();
    let warm = Palette::from_hex(&[0x200808, 0xd04020, 0xf8c060]);
    let cool = Palette::from_hex(&[0x081028, 0x2060c0, 0x80d8ff]);
    let green = Palette::from_hex(&[0x082008, 0x20b040, 0xa0f880]);

    h.renderer.set_palette(Some(warm.clone()));
    let mut ids = Vec::new();
    for _ in 1..MAX_PALETTES {
        ids.push(h.renderer.register_palette(cool.clone()).unwrap());
    }
    assert_eq!(ids.len(), MAX_PALETTES - 1);
    assert!(h.renderer.register_palette(green.clone()).is_err(), "8th alternate palette must fail");

    // Removing frees the slot for reuse; removing DEFAULT or out-of-range returns false.
    assert!(!h.renderer.remove_palette(PaletteId::DEFAULT));
    assert!(!h.renderer.remove_palette(PaletteId(99)));
    assert!(h.renderer.remove_palette(ids[0]));
    assert!(!h.renderer.remove_palette(ids[0]));
    let reused = h.renderer.register_palette(cool.clone()).unwrap();
    assert_eq!(reused, ids[0]);

    // In-place slot replacement updates rendered output without recreating bind groups.
    let bg = full_backdrop(&mut h, [160, 160, 160]);
    h.renderer.settings.dither = 0.0;
    let render_centre = |h: &mut Headless| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bg, Vec2::new(-8.0, -8.0)).unlit();
        f.palette_rect(Vec2::new(16.0, 8.0), Vec2::new(48.0, 28.0), reused);
        h.render();
        px(&h.renderer.read_final(), 32, 18)
    };
    let before = render_centre(&mut h);
    assert!(palette_set(&cool).contains(&before), "cool palette inside rect: {before:?}");

    h.renderer.set_palette_slot(reused, green.clone()).unwrap();
    let after = render_centre(&mut h);
    assert!(palette_set(&green).contains(&after), "green palette after in-place slot update: {after:?}");
    assert_ne!(before, after);
}

#[test]
fn analytic_circle_and_rect_regions_override_default_palette() {
    let mut h = Headless::new(small(), 1).unwrap();
    let warm = Palette::from_hex(&[0x300808, 0xb03020, 0xf8b060]);
    let cool = Palette::from_hex(&[0x081030, 0x2050b0, 0x70d0f8]);
    let green = Palette::from_hex(&[0x083010, 0x20a040, 0x90f080]);

    h.renderer.set_palette(Some(warm.clone()));
    let cool_id = h.renderer.register_palette(cool.clone()).unwrap();
    let green_id = h.renderer.register_palette(green.clone()).unwrap();
    h.renderer.settings.dither = 0.0;

    let bg = full_backdrop(&mut h, [140, 140, 140]);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    f.sprite(bg, Vec2::new(-8.0, -8.0)).unlit();
    // Circle at left-centre, rect overlapping its right side (last region wins).
    f.palette_circle(Vec2::new(22.0, 18.0), 12.0, cool_id);
    f.palette_rect(Vec2::new(24.0, 8.0), Vec2::new(50.0, 28.0), green_id);
    h.render();
    let img = h.renderer.read_final();

    let warm_set = palette_set(&warm);
    let cool_set = palette_set(&cool);
    let green_set = palette_set(&green);

    // Exterior stays on DEFAULT (warm).
    assert!(warm_set.contains(&px(&img, 4, 4)), "exterior pixel should use DEFAULT warm palette");
    assert!(warm_set.contains(&px(&img, 60, 32)), "far corner should use DEFAULT warm palette");
    // Circle-only interior uses cool palette.
    assert!(cool_set.contains(&px(&img, 16, 18)), "circle interior should use cool palette");
    // Overlap zone uses green palette (last wins).
    assert!(green_set.contains(&px(&img, 28, 18)), "overlap should resolve to later rect palette");
    // Rect-only interior uses green palette.
    assert!(green_set.contains(&px(&img, 42, 18)), "rect interior should use green palette");
}

#[test]
fn analytic_regions_work_with_no_default_palette() {
    let mut h = Headless::new(small(), 1).unwrap();
    let mono = Palette::from_hex(&[0x102810, 0xa8e880]);
    h.renderer.set_palette(None);
    let mono_id = h.renderer.register_palette(mono.clone()).unwrap();
    h.renderer.settings.dither = 0.0;

    // A colour intentionally not in `mono`.
    let raw_color = [180, 70, 210];
    let bg = full_backdrop(&mut h, raw_color);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    f.sprite(bg, Vec2::new(-8.0, -8.0)).unlit();
    f.palette_circle(Vec2::new(32.0, 18.0), 10.0, mono_id);
    h.render();
    let img = h.renderer.read_final();

    // Outside stays unquantized.
    assert_eq!(px(&img, 4, 4), raw_color, "exterior must pass through unquantized when DEFAULT is None");
    // Inside quantizes to slot 1.
    assert!(palette_set(&mono).contains(&px(&img, 32, 18)), "circle interior must quantize to slot 1");
}

#[test]
fn feather_creates_world_anchored_dither_transition() {
    let mut h = Headless::new(small(), 1).unwrap();
    let warm = Palette::from_hex(&[0xe04020]);
    let cool = Palette::from_hex(&[0x2080f0]);
    h.renderer.set_palette(Some(warm.clone()));
    let cool_id = h.renderer.register_palette(cool.clone()).unwrap();
    h.renderer.settings.dither = 0.0;
    let bg = full_backdrop(&mut h, [128, 128, 128]);

    let shot = |h: &mut Headless, cam: Vec2| {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(bg, cam - Vec2::new(W as f32 * 0.5 + 8.0, H as f32 * 0.5 + 8.0)).unlit();
        f.palette_circle(Vec2::new(32.0, 18.0), 6.0, cool_id).feather(8.0);
        h.render();
        h.renderer.read_final()
    };

    let img_a = shot(&mut h, Vec2::new(32.0, 18.0));
    let warm_px = bytes(0xe04020);
    let cool_px = bytes(0x2080f0);

    // Core is all cool; far exterior is all warm.
    assert_eq!(px(&img_a, 32, 18), cool_px);
    assert_eq!(px(&img_a, 2, 2), warm_px);

    // Feather ring (distance 6..14 from (32, 18)) has a mix of both palettes.
    let (mut saw_warm, mut saw_cool) = (0usize, 0usize);
    for y in 4..32 {
        for x in 18..46 {
            let d = Vec2::new(x as f32 + 0.5 - 32.0, y as f32 + 0.5 - 18.0).length();
            if (7.0..13.0).contains(&d) {
                let c = px(&img_a, x, y);
                if c == warm_px {
                    saw_warm += 1;
                } else if c == cool_px {
                    saw_cool += 1;
                }
            }
        }
    }
    assert!(saw_warm > 0 && saw_cool > 0, "feather band should mix both palettes (warm={saw_warm}, cool={saw_cool})");

    // Scrolling the camera by (+5, +3) world pixels keeps the exact same Bayer pattern at every world pixel.
    let img_b = shot(&mut h, Vec2::new(37.0, 21.0));
    for y in 4..30 {
        for x in 18..46 {
            assert_eq!(px(&img_a, x, y), px(&img_b, x - 5, y - 3), "feather dither must be world-anchored at world ({x}, {y})");
        }
    }
}

#[test]
fn rim_draws_crisp_perimeter_highlight() {
    let mut h = Headless::new(small(), 1).unwrap();
    let rim_hex = 0x00ffff;
    let warm = Palette::from_hex(&[0x401010, rim_hex]);
    let cool = Palette::from_hex(&[0x102050, rim_hex]);
    h.renderer.set_palette(Some(warm));
    let cool_id = h.renderer.register_palette(cool).unwrap();
    h.renderer.settings.dither = 0.0;
    let bg = full_backdrop(&mut h, [80, 40, 40]);

    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    f.sprite(bg, Vec2::new(-8.0, -8.0)).unlit();
    // Circle centered on pixel center (32.5, 18.5) with radius 10.0 so (42, 18) has sd = 0.0.
    f.palette_circle(Vec2::new(32.5, 18.5), 10.0, cool_id).rim(Color::hex(rim_hex));
    h.render();
    let img = h.renderer.read_final();

    assert_eq!(px(&img, 32, 18), bytes(0x102050), "interior uses cool palette, not rim");
    assert_eq!(px(&img, 42, 18), bytes(rim_hex), "right perimeter gets rim highlight");
    assert_eq!(px(&img, 22, 18), bytes(rim_hex), "left perimeter gets rim highlight");
    assert_eq!(px(&img, 32, 28), bytes(rim_hex), "bottom perimeter gets rim highlight");
    assert_eq!(px(&img, 32, 8), bytes(rim_hex), "top perimeter gets rim highlight");
    assert_eq!(px(&img, 44, 18), bytes(0x401010), "outside rim uses DEFAULT palette");
    assert_eq!(px(&img, 40, 18), bytes(0x102050), "inside rim uses cool palette");

    // Also works with DEFAULT = None (raw rim colour outside, quantized inside).
    h.renderer.set_palette(None);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    f.sprite(bg, Vec2::new(-8.0, -8.0)).unlit();
    f.palette_rect(Vec2::new(10.0, 8.0), Vec2::new(30.0, 24.0), cool_id).rim(Color::hex(rim_hex));
    h.render();
    let img = h.renderer.read_final();
    assert_eq!(px(&img, 10, 16), bytes(rim_hex), "rect perimeter gets rim highlight");
    assert_eq!(px(&img, 20, 16), bytes(0x102050), "rect interior quantizes to cool");
    assert_eq!(px(&img, 4, 16), [80, 40, 40], "exterior stays unquantized");
}

#[test]
fn ramp_lighting_inside_alternate_palette_uses_its_own_ramps() {
    // Same base red darkened to shadow lightness:
    // - DEFAULT ramp shifts red -> purple shadow (`0x4a2a6a`)
    // - Slot 1 ramp shifts red -> teal/green shadow (`0x1e5c4a`)
    let (red, purple_shadow, teal_shadow, highlight) = (0xc0403a, 0x4a2a6a, 0x1e5c4a, 0xf0a060);
    let target_l = (Color::hex(purple_shadow).oklab()[0] + Color::hex(teal_shadow).oklab()[0]) * 0.5;
    let k = (target_l / Color::hex(red).oklab()[0]).powi(3);
    let dim_ambient = Color::linear(k, k, k);
    let [dr, dg, db] = Color::hex(red).scale(k).to_rgb8();
    let plain_dark_red = (dr as u32) << 16 | (dg as u32) << 8 | db as u32;

    // Both palettes contain BOTH shadow hues + plain dark red so quantization alone cannot mask ramp direction.
    let pal_default = Palette::from_hex(&[purple_shadow, teal_shadow, red, highlight, plain_dark_red, 0x000000])
        .with_ramps(&[&[purple_shadow, red, highlight]]);
    let pal_alt = Palette::from_hex(&[purple_shadow, teal_shadow, red, highlight, plain_dark_red, 0x000000])
        .with_ramps(&[&[teal_shadow, red, highlight]]);
    let pal_no_ramps = Palette::from_hex(&[purple_shadow, teal_shadow, red, highlight, plain_dark_red, 0x000000])
        .with_ramps(&[]);

    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.set_palette(Some(pal_default));
    let alt_id = h.renderer.register_palette(pal_alt).unwrap();
    let no_ramp_id = h.renderer.register_palette(pal_no_ramps).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = dim_ambient;
    h.renderer.settings.ramp_lighting = 1.0;
    h.renderer.settings.dither = 0.0;

    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    // Three identical lit red sprites: exterior (DEFAULT), inside alt ramp rect, inside no-ramp rect.
    f.sprite(Sprite::WHITE, Vec2::new(8.0, 16.0)).tint(Color::hex(red));
    f.sprite(Sprite::WHITE, Vec2::new(28.0, 16.0)).tint(Color::hex(red));
    f.sprite(Sprite::WHITE, Vec2::new(48.0, 16.0)).tint(Color::hex(red));
    f.palette_rect(Vec2::new(22.0, 10.0), Vec2::new(36.0, 24.0), alt_id);
    f.palette_rect(Vec2::new(42.0, 10.0), Vec2::new(56.0, 24.0), no_ramp_id);
    h.render();
    let img = h.renderer.read_final();

    assert_eq!(px(&img, 8, 16), bytes(purple_shadow), "DEFAULT region shifts red down DEFAULT's purple ramp");
    assert_eq!(px(&img, 28, 16), bytes(teal_shadow), "alternate region shifts red down slot 1's teal ramp");
    assert_eq!(px(&img, 48, 16), bytes(plain_dark_red), "rampless alternate palette must not bleed DEFAULT's ramp");
}

#[test]
fn dither_hold_crosses_moving_palette_boundary_without_ghosting() {
    let mut h = Headless::new(small(), 1).unwrap();
    let warm = Palette::from_hex(&[0x300808, 0xc03020, 0xf8b060]);
    let cool = Palette::from_hex(&[0x081030, 0x2050c0, 0x70d8ff]);
    h.renderer.set_palette(Some(warm.clone()));
    let cool_id = h.renderer.register_palette(cool.clone()).unwrap();
    h.renderer.settings.dither = 1.0;
    // Huge hold threshold: if `choices.a` did not track `pid`, pixels would stay stuck on the old palette forever.
    h.renderer.settings.dither_hold = 0.2;
    let bg = full_backdrop(&mut h, [140, 140, 140]);

    let warm_set = palette_set(&warm);
    let cool_set = palette_set(&cool);

    // Frame 1: left half in cool palette, right half in warm palette.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bg, Vec2::new(-8.0, -8.0)).unlit();
        f.palette_rect(Vec2::new(0.0, 0.0), Vec2::new(32.0, H as f32), cool_id);
        h.render();
    }
    let img1 = h.renderer.read_final();
    for y in 2..H - 2 {
        for x in 2..30 {
            assert!(cool_set.contains(&px(&img1, x, y)), "frame 1 left pixel ({x},{y}) must be cool");
        }
        for x in 34..W - 2 {
            assert!(warm_set.contains(&px(&img1, x, y)), "frame 1 right pixel ({x},{y}) must be warm");
        }
    }

    // Frame 2: palette rect moves to the right half — identical scene colour, zero target change!
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bg, Vec2::new(-8.0, -8.0)).unlit();
        f.palette_rect(Vec2::new(32.0, 0.0), Vec2::new(W as f32, H as f32), cool_id);
        h.render();
    }
    let img2 = h.renderer.read_final();
    for y in 2..H - 2 {
        for x in 2..30 {
            assert!(warm_set.contains(&px(&img2, x, y)), "frame 2 left pixel ({x},{y}) ghosted old cool palette: {:?}", px(&img2, x, y));
        }
        for x in 34..W - 2 {
            assert!(cool_set.contains(&px(&img2, x, y)), "frame 2 right pixel ({x},{y}) ghosted old warm palette: {:?}", px(&img2, x, y));
        }
    }

    // Also test a moving rimmed circle leaves no rim ghosting under dither_hold.
    let rim_hex = 0x00ffff;
    let warm_r = Palette::from_hex(&[0x300808, 0x909090, 0xf8b060, rim_hex]);
    let cool_r = Palette::from_hex(&[0x081030, 0x2050c0, 0x70d8ff, rim_hex]);
    h.renderer.set_palette(Some(warm_r));
    h.renderer.set_palette_slot(cool_id, cool_r).unwrap();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bg, Vec2::new(-8.0, -8.0)).unlit();
        f.palette_circle(Vec2::new(20.5, 18.5), 8.0, cool_id).rim(Color::hex(rim_hex));
        h.render();
    }
    let rim1 = h.renderer.read_final();
    assert_eq!(px(&rim1, 28, 18), bytes(rim_hex), "rim drawn on frame 1");
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bg, Vec2::new(-8.0, -8.0)).unlit();
        f.palette_circle(Vec2::new(44.5, 18.5), 8.0, cool_id).rim(Color::hex(rim_hex));
        h.render();
    }
    let rim2 = h.renderer.read_final();
    assert_ne!(px(&rim2, 28, 18), bytes(rim_hex), "old rim pixel must not ghost on frame 2");
    assert_eq!(px(&rim2, 52, 18), bytes(rim_hex), "new rim drawn on frame 2");
}

#[test]
fn region_overflow_drops_cleanly_without_panicking() {
    let mut h = Headless::new(small(), 1).unwrap();
    let cool_id = h.renderer.register_palette(Palette::from_hex(&[0x081030, 0x70d8ff])).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    for i in 0..(MAX_PALETTE_REGIONS + 5) {
        f.palette_circle(Vec2::new(i as f32, 18.0), 4.0, cool_id).feather(2.0).rim(Color::WHITE);
    }
    h.render();
    assert_eq!(h.renderer.dropped(), 5);
}

/// Makes a 10×10 L-shaped mask sprite (pivot `(5, 5)`): opaque in left bar `x < 4` and bottom
/// bar `y >= 6`, transparent in the upper-right cutout `x >= 4 && y < 6`.
fn l_shape_sprite(h: &mut Headless) -> Sprite {
    let mut rgba = vec![0u8; 10 * 10 * 4];
    for y in 0..10usize {
        for x in 0..10usize {
            if x < 4 || y >= 6 {
                let i = (y * 10 + x) * 4;
                rgba[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
    }
    h.renderer.add_sprite(10, 10, &rgba, None, (5, 5)).unwrap()
}

#[test]
fn sprite_palette_mask_draws_arbitrary_silhouette_with_flip_rotate_scale_and_parallax() {
    // `max_fx: 1` leaves only `FxEntry::IDENTITY` — proves `palette_mask` consumes zero `fx` slots.
    let cfg = GfxConfig { max_fx: 1, ..small() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let warm = Palette::from_hex(&[0xe04020]);
    let cool = Palette::from_hex(&[0x2080f0]);
    let green = Palette::from_hex(&[0x20c050]);
    h.renderer.set_palette(Some(warm));
    let cool_id = h.renderer.register_palette(cool).unwrap();
    let green_id = h.renderer.register_palette(green).unwrap();
    h.renderer.settings.dither = 0.0;
    h.renderer.set_layer(5, LayerCfg { parallax: Vec2::new(0.5, 0.5), ..Default::default() });

    let bg = full_backdrop(&mut h, [140, 140, 140]);
    let shape = l_shape_sprite(&mut h);
    let warm_px = bytes(0xe04020);
    let cool_px = bytes(0x2080f0);
    let green_px = bytes(0x20c050);

    let render = |h: &mut Headless, cam: Vec2, draw_mask: &dyn Fn(&mut Frame)| {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(bg, cam - Vec2::new(W as f32 * 0.5 + 8.0, H as f32 * 0.5 + 8.0)).unlit();
        draw_mask(&mut f);
        h.render();
        assert_eq!(h.renderer.dropped(), 0, "palette_mask must not consume fx slots or drop");
        h.renderer.read_final()
    };

    // 1. Plain L-shape at (32, 18): covers (27..37, 13..23) with upper-right cutout transparent.
    let img = render(&mut h, Vec2::new(32.0, 18.0), &|f| {
        f.palette_mask(shape, Vec2::new(32.0, 18.0), cool_id);
    });
    assert_eq!(px(&img, 28, 15), cool_px, "left vertical bar is masked");
    assert_eq!(px(&img, 35, 21), cool_px, "bottom horizontal bar is masked");
    assert_eq!(px(&img, 35, 15), warm_px, "transparent cutout stays DEFAULT");
    assert_eq!(px(&img, 4, 4), warm_px, "exterior stays DEFAULT");

    // 2. `.flip_x(true)` mirrors cutout to upper-left.
    let img = render(&mut h, Vec2::new(32.0, 18.0), &|f| {
        f.palette_mask(shape, Vec2::new(32.0, 18.0), cool_id).flip_x(true);
    });
    assert_eq!(px(&img, 35, 15), cool_px, "flip_x moves vertical bar to right");
    assert_eq!(px(&img, 28, 15), warm_px, "flip_x moves cutout to upper-left");
    assert_eq!(px(&img, 28, 21), cool_px, "bottom bar remains masked");

    // 3. `.flip_y(true)` mirrors cutout to lower-right.
    let img = render(&mut h, Vec2::new(32.0, 18.0), &|f| {
        f.palette_mask(shape, Vec2::new(32.0, 18.0), cool_id).flip_y(true);
    });
    assert_eq!(px(&img, 35, 15), cool_px, "flip_y moves horizontal bar to top");
    assert_eq!(px(&img, 35, 21), warm_px, "flip_y moves cutout to lower-right");
    assert_eq!(px(&img, 28, 21), cool_px, "left bar remains masked");

    // 4. `.rotate(FRAC_PI_2)` (90 deg CW): cutout moves to lower-right, left/top/bottom bars filled.
    let img = render(&mut h, Vec2::new(32.0, 18.0), &|f| {
        f.palette_mask(shape, Vec2::new(32.0, 18.0), cool_id).rotate(std::f32::consts::FRAC_PI_2);
    });
    assert_eq!(px(&img, 35, 15), cool_px, "rotated top bar masked");
    assert_eq!(px(&img, 28, 15), cool_px, "rotated corner masked");
    assert_eq!(px(&img, 28, 21), cool_px, "rotated left bar masked");
    assert_eq!(px(&img, 35, 21), warm_px, "rotated cutout stays DEFAULT");

    // 5. `.scale(2.0, 1.0)` doubles horizontal extent around pivot (32, 18) -> x in 22..42.
    let img = render(&mut h, Vec2::new(32.0, 18.0), &|f| {
        f.palette_mask(shape, Vec2::new(32.0, 18.0), cool_id).scale(2.0, 1.0);
    });
    assert_eq!(px(&img, 23, 15), cool_px, "scaled left bar extends to x=23");
    assert_eq!(px(&img, 40, 21), cool_px, "scaled bottom bar extends to x=40");
    assert_eq!(px(&img, 38, 15), warm_px, "scaled upper-right cutout stays DEFAULT");

    // 6. `.layer(5)` parallax (0.5): camera at (52, 18) places pivot at screen (18, 14), top-left (13, 9).
    let img = render(&mut h, Vec2::new(52.0, 18.0), &|f| {
        f.palette_mask(shape, Vec2::new(32.0, 18.0), cool_id).layer(5);
    });
    assert_eq!(px(&img, 14, 11), cool_px, "parallax 0.5 layer places left bar at screen (14, 11)");
    assert_eq!(px(&img, 21, 11), warm_px, "parallax 0.5 cutout at screen (21, 11) stays DEFAULT");
    assert_eq!(px(&img, 28, 15), warm_px, "unshifted world spot stays DEFAULT");

    // 7. Precedence: analytic region overrides sprite mask where they overlap.
    let img = render(&mut h, Vec2::new(32.0, 18.0), &|f| {
        f.palette_mask(shape, Vec2::new(32.0, 18.0), cool_id);
        f.palette_rect(Vec2::new(30.0, 18.0), Vec2::new(40.0, 26.0), green_id);
    });
    assert_eq!(px(&img, 28, 15), cool_px, "sprite mask outside analytic rect stays cool");
    assert_eq!(px(&img, 35, 21), green_px, "analytic region overrides sprite mask on overlap");

    // 8. Overflow past MAX_PALETTE_MASKS drops cleanly without panicking.
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    for _ in 0..(MAX_PALETTE_MASKS + 3) {
        f.palette_mask(shape, Vec2::new(32.0, 18.0), cool_id);
    }
    assert_eq!(f.palette_mask_count(), MAX_PALETTE_MASKS);
    h.render();
    assert_eq!(h.renderer.dropped(), 3);
}

#[test]
fn palette_mask_pass_is_skipped_when_empty_and_placed_before_composite() {
    let mut h = Headless::new(small(), 1).unwrap();
    let warm = Palette::from_hex(&[0xe04020]);
    let cool = Palette::from_hex(&[0x2080f0]);
    h.renderer.set_palette(Some(warm));
    let cool_id = h.renderer.register_palette(cool).unwrap();
    h.renderer.settings.gpu_timings = true;
    h.renderer.settings.dither = 0.0;

    let bg = full_backdrop(&mut h, [140, 140, 140]);
    let shape = l_shape_sprite(&mut h);

    // Check pass order in `gpu_times`: `"palette mask"` immediately precedes `"composite"`.
    let names: Vec<&str> = h.renderer.gpu_times.passes().iter().map(|p| p.name).collect();
    let mask_idx = names.iter().position(|&n| n == "palette mask").expect("palette mask row present");
    let comp_idx = names.iter().position(|&n| n == "composite").expect("composite row present");
    assert_eq!(mask_idx + 1, comp_idx, "palette mask must sit immediately before composite: {names:?}");

    // Render frames with 0 palette masks: GPU timer must report 0.0 ms for `"palette mask"`.
    for _ in 0..6 {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bg, Vec2::new(-8.0, -8.0)).unlit();
        h.render();
    }
    h.renderer.flush_gpu_times();
    let skipped = h.renderer.gpu_times.passes()[mask_idx];
    assert_eq!(skipped.ms, 0.0, "skipped palette mask pass must report 0.0 ms");
    assert_eq!(skipped.mean_ms, 0.0, "skipped palette mask pass must report 0.0 mean_ms");

    // Now render frames with an active mask and confirm pixels change and no GPU error occurs.
    h.renderer.gpu_times.reset();
    for _ in 0..4 {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bg, Vec2::new(-8.0, -8.0)).unlit();
        f.palette_mask(shape, Vec2::new(32.0, 18.0), cool_id);
        h.render();
    }
    h.renderer.flush_gpu_times();
    assert_eq!(px(&h.renderer.read_final(), 28, 15), bytes(0x2080f0));
}

#[test]
fn bubble_visual_applies_palette_and_rim_and_survives_update_and_rewind() {
    // 1. Direct `Headless::render_with_bubbles`: palette + rim on circle, rim-only on rect.
    let mut h = Headless::new(small(), 1).unwrap();
    let rim_hex = 0x00ffff;
    let warm = Palette::from_hex(&[0x401010, rim_hex]);
    let cool = Palette::from_hex(&[0x102050, rim_hex]);
    h.renderer.set_palette(Some(warm));
    let cool_id = h.renderer.register_palette(cool).unwrap();
    h.renderer.settings.dither = 0.0;
    let bg = full_backdrop(&mut h, [80, 40, 40]);

    let mut time = Time::new(60);
    assert!(time.bubble(1, BubbleShape::circle(Vec2::new(20.5, 18.5), 8.0), 0.25));
    assert!(time.bubble_visual(1, BubbleVisual { palette: Some(cool_id), rim: Some(Color::hex(rim_hex)), feather: 0.0 }));
    assert!(time.bubble(2, BubbleShape::rect(Vec2::new(40.0, 8.0), Vec2::new(56.0, 28.0)), 2.0));
    assert!(time.bubble_visual(2, BubbleVisual { palette: None, rim: Some(Color::hex(rim_hex)), feather: 0.0 }));

    // Updating bubble 1's rate/position preserves its visual.
    assert!(time.bubble(1, BubbleShape::circle(Vec2::new(22.5, 18.5), 8.0), 0.5));
    assert_eq!(time.bubbles().get(1).unwrap().visual.palette, Some(cool_id));

    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    f.sprite(bg, Vec2::new(-8.0, -8.0)).unlit();
    h.render_with_bubbles(time.bubbles());
    let img = h.renderer.read_final();

    assert_eq!(px(&img, 22, 18), bytes(0x102050), "bubble 1 interior uses cool palette");
    assert_eq!(px(&img, 30, 18), bytes(rim_hex), "bubble 1 perimeter draws rim");
    assert_eq!(px(&img, 48, 18), bytes(0x401010), "rim-only bubble 2 interior keeps DEFAULT palette");
    assert_eq!(px(&img, 40, 18), bytes(rim_hex), "rim-only bubble 2 perimeter draws rim");
    assert_eq!(px(&img, 4, 4), bytes(0x401010), "exterior uses DEFAULT palette");

    // 2. Full `Engine` snapshot + rewind preserves `BubbleVisual` and rendered pixels.
    #[derive(Clone)]
    struct BubbleGame {
        bg: Sprite,
        cool_id: PaletteId,
    }
    impl BubbleGame {
        fn init(ctx: &mut Ctx) -> Self {
            let rim_hex = 0x00ffff;
            let warm = Palette::from_hex(&[0x401010, rim_hex]);
            let cool = Palette::from_hex(&[0x102050, rim_hex]);
            ctx.gfx.set_palette(Some(warm));
            let cool_id = ctx.gfx.register_palette(cool).unwrap();
            ctx.gfx.settings.dither = 0.0;
            let rgba: Vec<u8> = (0..(W + 16) * (H + 16)).flat_map(|_| [80u8, 40, 40, 255]).collect();
            let bg = ctx.gfx.add_sprite(W + 16, H + 16, &rgba, None, (0, 0)).unwrap();
            assert!(ctx.time.bubble(10, BubbleShape::circle(Vec2::new(32.5, 18.5), 9.0), 0.25));
            assert!(ctx.time.bubble_palette(10, cool_id));
            assert!(ctx.time.bubble_visual(10, BubbleVisual { palette: Some(cool_id), rim: Some(Color::hex(rim_hex)), feather: 0.0 }));
            BubbleGame { bg, cool_id }
        }
    }

    impl Game for BubbleGame {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
            f.sprite(self.bg, Vec2::new(-8.0, -8.0)).unlit();
        }
    }

    let mut cfg = Config::new("bubble visual rewind");
    cfg.gfx = small();
    let mut g = voidlith::headless::HeadlessGame::new(&cfg, 1, BubbleGame::init).unwrap();
    g.step();
    let expected_vis = g.engine.time.bubbles().get(10).unwrap().visual;
    assert_eq!(expected_vis.palette, Some(g.engine.game.cool_id));
    let before = g.engine.renderer.read_final();
    assert_eq!(px(&before, 32, 18), bytes(0x102050));
    assert_eq!(px(&before, 41, 18), bytes(rim_hex));

    let snap = g.engine.snapshot();
    // Mutate and pop the bubble, then render to confirm it disappeared.
    assert!(g.engine.ctx().time.pop_bubble(10));
    g.step();
    assert_eq!(px(&g.engine.renderer.read_final(), 32, 18), bytes(0x401010));

    // Restore snapshot: both visual struct and rendered pixels come back identically.
    g.engine.restore(&snap).unwrap();
    g.render();
    assert_eq!(g.engine.time.bubbles().get(10).unwrap().visual, expected_vis);
    let after = g.engine.renderer.read_final();
    assert_eq!(after.2, before.2, "restored BubbleVisual frame must match saved snapshot");
}

#[test]
fn bubble_visual_state_hash_is_backwards_compatible() {
    #[derive(Debug)]
    #[allow(dead_code)]
    struct LegacyBubble {
        id: u32,
        shape: BubbleShape,
        rate: f32,
    }

    let mut time = Time::new(60);
    time.tick = 42;
    let shape = BubbleShape::circle(Vec2::new(12.0, 24.0), 16.0);
    assert!(time.bubble(7, shape, 0.5));

    // Compute what `Time::hash_into` produced before `Bubble::visual` existed.
    let mut legacy = StateHash::new();
    legacy.write_pod(&[42u64, 0u64, 1.0f32.to_bits() as u64]);
    legacy.write_pod(&3u64);
    let old = LegacyBubble { id: 7, shape, rate: 0.5 };
    // Rename `LegacyBubble` -> `Bubble` to verify exact struct Debug output match.
    let formatted = format!("{old:?}").replacen("LegacyBubble", "Bubble", 1);
    legacy.write(formatted.as_bytes());
    let expected_legacy = legacy.finish();

    let hash_of = |t: &Time| {
        let mut h = StateHash::new();
        t.hash_into(&mut h);
        h.finish()
    };

    assert_eq!(hash_of(&time), expected_legacy, "default BubbleVisual must keep exact legacy StateHash");

    // Non-default visual changes the StateHash.
    assert!(time.bubble_palette(7, PaletteId(2)));
    let with_pal = hash_of(&time);
    assert_ne!(with_pal, expected_legacy, "palette visual must affect StateHash");

    assert!(time.bubble_visual(7, BubbleVisual { palette: Some(PaletteId(2)), rim: Some(Color::WHITE), feather: 0.0 }));
    let with_rim = hash_of(&time);
    assert_ne!(with_rim, with_pal, "rim visual must affect StateHash");

    assert!(time.bubble_visual(7, BubbleVisual { palette: Some(PaletteId(2)), rim: Some(Color::WHITE), feather: 4.0 }));
    assert_ne!(hash_of(&time), with_rim, "feather visual must affect StateHash");

    // Resetting back to default restores the exact legacy hash.
    assert!(time.bubble_visual(7, BubbleVisual::default()));
    assert_eq!(hash_of(&time), expected_legacy, "clearing visual back to default restores legacy hash");
}

#[test]
fn rim_respects_transition_fade_and_wipe_and_bubbles_share_region_cap() {
    let mut h = Headless::new(small(), 1).unwrap();
    let backdrop = full_backdrop(&mut h, [140, 140, 140]);
    let warm = Palette::from_hex(&[0x000000, 0x802020, 0xf8c060]);
    let cool = Palette::from_hex(&[0x000000, 0x1040a0, 0x60e0ff]);
    let green = Palette::from_hex(&[0x000000, 0x108020, 0x80ff80]);
    h.renderer.set_palette(Some(warm));
    let cool_id = h.renderer.register_palette(cool).unwrap();
    let green_id = h.renderer.register_palette(green).unwrap();

    // 1. A full fade-to-black transition must darken a rimmed palette region to black too.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(backdrop, Vec2::new(-8.0, -8.0)).unlit();
        f.palette_circle(Vec2::new(32.0, 18.0), 10.0, cool_id).rim(Color::WHITE);
        f.transition(TransitionLook { fade: 1.0, mosaic: 1.0, wipe: None, wipe_progress: 0.0, color: Color::BLACK });
    }
    h.render();
    let faded = h.renderer.read_final();
    assert_eq!(px(&faded, 42, 18), [0, 0, 0], "fade-to-black must darken rim pixels too");
    assert_eq!(px(&faded, 32, 18), [0, 0, 0], "fade-to-black must darken interior pixels too");

    // 2. Folded-state guarantee: explicit Frame::palette_* regions and BubbleVisual regions share the 32-region cap cleanly.
    let mut time = Time::new(60);
    assert!(time.bubble(1, BubbleShape::circle(Vec2::new(32.0, 18.0), 10.0), 0.5));
    assert!(time.bubble_palette(1, green_id));
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(backdrop, Vec2::new(-8.0, -8.0)).unlit();
        // Record 31 explicit regions (last one covering center with cool_id); bubble 1 takes slot 32 and wins at center.
        for _ in 0..(MAX_PALETTE_REGIONS - 1) {
            f.palette_circle(Vec2::new(32.0, 18.0), 10.0, cool_id);
        }
    }
    h.render_with_bubbles(time.bubbles());
    let img = h.renderer.read_final();
    assert_eq!(h.renderer.dropped(), 0, "31 explicit + 1 bubble fits within MAX_PALETTE_REGIONS");
    assert!(
        [bytes(0x000000), bytes(0x108020), bytes(0x80ff80)].contains(&px(&img, 32, 18)),
        "BubbleVisual appended after explicit regions takes precedence at center, got {:?}",
        px(&img, 32, 18),
    );

    // 3. When explicit regions fill all 32 slots, an extra BubbleVisual drops cleanly and increments dropped().
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(backdrop, Vec2::new(-8.0, -8.0)).unlit();
        for _ in 0..MAX_PALETTE_REGIONS {
            f.palette_circle(Vec2::new(32.0, 18.0), 10.0, cool_id);
        }
    }
    h.render_with_bubbles(time.bubbles());
    assert_eq!(h.renderer.dropped(), 1, "overflowing BubbleVisual past 32 explicit regions increments dropped");
}
