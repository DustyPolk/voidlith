//! Pixel-perfect primitives and ribbons:
//! Pass 1 opaque geometry (G-buffer, GI emission, SDF shadows, depth ordering, parallax,
//! Bayer dithered opacity) and Pass 9 translucent blending (`Alpha`, `Additive`, `Multiply`),
//! plus capacity overflow without panicking.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::assets::pack_aux_alpha;
use voidlith::gfx::{BufferView, Gi, LayerCfg};
use voidlith::gfx::primitives::RibbonPoint;
use voidlith::gfx::translucent::Blend;
use voidlith::sim::Rewind;
use voidlith::sim::fx::MAX_SCRIPT_PRIMS;

fn at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn linear(byte: u32) -> f32 {
    let c = byte as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn srgb8(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

fn rgb(hex: u32) -> [f32; 3] {
    [linear((hex >> 16) & 255), linear((hex >> 8) & 255), linear(hex & 255)]
}

fn close(got: [u8; 3], want: [f32; 3], what: &str) {
    let want = want.map(srgb8);
    let off = got.iter().zip(want).map(|(&g, w)| (g as i32 - w as i32).abs()).max().unwrap();
    assert!(off <= 2, "{what}: got {got:?}, want {want:?}");
}

fn make_headless(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig {
        virtual_size: (w, h),
        guard: 8,
        max_sprites: 128,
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

#[test]
fn crisp_lines_horizontal_vertical_diagonal_and_width() {
    let mut h = make_headless(64, 32);
    {
        let mut f = begin_top_left(&mut h);
        // 1px horizontal line at y=6, x=5..=20
        f.line(Vec2::new(5.0, 6.0), Vec2::new(20.0, 6.0), Color::hex(0xff0000));
        // 1px vertical line at x=28, y=4..=20
        f.line(Vec2::new(28.0, 4.0), Vec2::new(28.0, 20.0), Color::hex(0x00ff00));
        // 1px 45-deg diagonal from (38, 4) to (48, 14)
        f.line(Vec2::new(38.0, 4.0), Vec2::new(48.0, 14.0), Color::hex(0x0000ff));
        // 3px wide horizontal line at y=22, x=5..=20 (rows 21, 22, 23)
        f.line(Vec2::new(5.0, 22.0), Vec2::new(20.0, 22.0), Color::hex(0xffff00)).width(3.0);
    }
    h.render();
    let img = h.renderer.read_final();

    // Horizontal 1px
    for x in 5..=20 {
        assert_eq!(at(&img, x, 6), [255, 0, 0], "h-line at ({x}, 6)");
        assert_eq!(at(&img, x, 5), [0, 0, 0], "above h-line at ({x}, 5)");
        assert_eq!(at(&img, x, 7), [0, 0, 0], "below h-line at ({x}, 7)");
    }
    assert_eq!(at(&img, 4, 6), [0, 0, 0]);
    assert_eq!(at(&img, 21, 6), [0, 0, 0]);

    // Vertical 1px
    for y in 4..=20 {
        assert_eq!(at(&img, 28, y), [0, 255, 0], "v-line at (28, {y})");
        assert_eq!(at(&img, 27, y), [0, 0, 0], "left of v-line at (27, {y})");
        assert_eq!(at(&img, 29, y), [0, 0, 0], "right of v-line at (29, {y})");
    }
    assert_eq!(at(&img, 28, 3), [0, 0, 0]);
    assert_eq!(at(&img, 28, 21), [0, 0, 0]);

    // Diagonal 1px
    for i in 0..=10 {
        assert_eq!(at(&img, 38 + i, 4 + i), [0, 0, 255], "diag at ({}, {})", 38 + i, 4 + i);
        assert_eq!(at(&img, 38 + i, 5 + i), [0, 0, 0], "diag off-pixel below");
        assert_eq!(at(&img, 39 + i, 4 + i), [0, 0, 0], "diag off-pixel right");
    }

    // 3px wide horizontal line
    for x in 5..=20 {
        for y in 21..=23 {
            assert_eq!(at(&img, x, y), [255, 255, 0], "wide line at ({x}, {y})");
        }
        assert_eq!(at(&img, x, 20), [0, 0, 0]);
        assert_eq!(at(&img, x, 24), [0, 0, 0]);
    }
}

#[test]
fn rects_and_rect_outlines_are_pixel_exact() {
    let mut h = make_headless(64, 32);
    h.renderer.settings.pixel_snap = true;
    {
        let mut f = begin_top_left(&mut h);
        f.rect(Vec2::new(4.2, 5.7), Vec2::new(10.0, 6.0), Color::hex(0xff0000));
        f.rect_outline(Vec2::new(20.0, 4.0), Vec2::new(12.0, 10.0), 2.0, Color::hex(0x00ff00));
        // Thick outline >= half size becomes a solid rect
        f.rect_outline(Vec2::new(40.0, 6.0), Vec2::new(6.0, 6.0), 4.0, Color::hex(0x0000ff));
    }
    h.render();
    let img = h.renderer.read_final();

    // Filled rect (4..14, 5..11)
    for y in 4..=12 {
        for x in 3..=15 {
            let inside = (4..14).contains(&x) && (5..11).contains(&y);
            let want = if inside { [255, 0, 0] } else { [0, 0, 0] };
            assert_eq!(at(&img, x, y), want, "rect at ({x}, {y})");
        }
    }

    // Outline rect (20..32, 4..14), thickness 2 -> hollow interior (22..30, 6..12)
    for y in 3..=15 {
        for x in 19..=33 {
            let in_outer = (20..32).contains(&x) && (4..14).contains(&y);
            let in_hole = (22..30).contains(&x) && (6..12).contains(&y);
            let want = if in_outer && !in_hole { [0, 255, 0] } else { [0, 0, 0] };
            assert_eq!(at(&img, x, y), want, "outline at ({x}, {y})");
        }
    }

    // Thick outline solid fallback (40..46, 6..12)
    for y in 6..12 {
        for x in 40..46 {
            assert_eq!(at(&img, x, y), [0, 0, 255], "solid outline fallback at ({x}, {y})");
        }
    }
}

#[test]
fn circles_and_rings_are_exact_8way_symmetric() {
    let mut h = make_headless(64, 32);
    let cx = 16i32;
    let cy = 16i32;
    let r = 6i32;

    let rx = 44i32;
    let ry = 16i32;
    let r_out = 7i32;
    let thick = 2i32;
    let r_in = r_out - thick;

    {
        let mut f = begin_top_left(&mut h);
        f.circle(Vec2::new(cx as f32, cy as f32), r as f32, Color::hex(0x00ffff));
        f.ring(Vec2::new(rx as f32, ry as f32), r_out as f32, thick as f32, Color::hex(0xffff00));
    }
    h.render();
    let img = h.renderer.read_final();

    for dy in -(r + 2)..=(r + 2) {
        for dx in -(r + 2)..=(r + 2) {
            let got = at(&img, (cx + dx) as u32, (cy + dy) as u32);
            let want = if dx * dx + dy * dy <= r * r { [0, 255, 255] } else { [0, 0, 0] };
            assert_eq!(got, want, "circle offset ({dx}, {dy})");
            // Explicit 8-way symmetry check
            assert_eq!(got, at(&img, (cx - dx) as u32, (cy + dy) as u32));
            assert_eq!(got, at(&img, (cx + dx) as u32, (cy - dy) as u32));
            assert_eq!(got, at(&img, (cx + dy) as u32, (cy + dx) as u32));
        }
    }

    for dy in -(r_out + 2)..=(r_out + 2) {
        for dx in -(r_out + 2)..=(r_out + 2) {
            let d2 = dx * dx + dy * dy;
            let got = at(&img, (rx + dx) as u32, (ry + dy) as u32);
            let want = if d2 <= r_out * r_out && d2 > r_in * r_in { [255, 255, 0] } else { [0, 0, 0] };
            assert_eq!(got, want, "ring offset ({dx}, {dy})");
            assert_eq!(got, at(&img, (rx - dx) as u32, (ry + dy) as u32));
            assert_eq!(got, at(&img, (rx + dx) as u32, (ry - dy) as u32));
            assert_eq!(got, at(&img, (rx + dy) as u32, (ry + dx) as u32));
        }
    }
    assert_eq!(at(&img, rx as u32, ry as u32), [0, 0, 0], "ring center is hollow");
}

#[test]
fn concave_polygon_ear_clipping_and_polyline_corners() {
    let mut h = make_headless(64, 32);
    // Concave U-shape: outer 4..24 x 4..24, inner notch 10..18 x 4..16
    let u_shape = [
        Vec2::new(4.0, 4.0),
        Vec2::new(10.0, 4.0),
        Vec2::new(10.0, 16.0),
        Vec2::new(18.0, 16.0),
        Vec2::new(18.0, 4.0),
        Vec2::new(24.0, 4.0),
        Vec2::new(24.0, 24.0),
        Vec2::new(4.0, 24.0),
    ];
    // Right-angle polyline
    let bend = [Vec2::new(34.0, 8.0), Vec2::new(50.0, 8.0), Vec2::new(50.0, 22.0)];
    {
        let mut f = begin_top_left(&mut h);
        f.polygon(&u_shape, Color::hex(0xff00ff));
        f.polyline(&bend, 1.0, Color::hex(0x00ff00));
    }
    h.render();
    let img = h.renderer.read_final();

    // Left arm, right arm, and bottom bridge are filled
    assert_eq!(at(&img, 7, 10), [255, 0, 255], "left arm");
    assert_eq!(at(&img, 21, 10), [255, 0, 255], "right arm");
    assert_eq!(at(&img, 14, 20), [255, 0, 255], "bottom bridge");
    // Concave notch MUST remain empty (a naive triangle fan would wrongly fill it)
    assert_eq!(at(&img, 14, 10), [0, 0, 0], "concave notch stays empty");
    assert_eq!(at(&img, 14, 6), [0, 0, 0], "concave notch top stays empty");

    // Polyline L-bend
    for x in 34..=50 {
        assert_eq!(at(&img, x, 8), [0, 255, 0], "polyline horizontal leg at ({x}, 8)");
    }
    for y in 8..=22 {
        assert_eq!(at(&img, 50, y), [0, 255, 0], "polyline vertical leg at (50, {y})");
    }
    assert_eq!(at(&img, 42, 15), [0, 0, 0], "inside bend stays empty");
}

#[test]
fn textured_ribbon_samples_sprite_nearest_neighbor() {
    let mut h = make_headless(64, 32);
    // 2x2 sprite: top-left red, top-right green, bottom-left blue, bottom-right yellow
    let rgba: [u8; 16] = [
        255, 0, 0, 255, // (0, 0) red
        0, 255, 0, 255, // (1, 0) green
        0, 0, 255, 255, // (0, 1) blue
        255, 255, 0, 255, // (1, 1) yellow
    ];
    let tex = h.renderer.add_sprite(2, 2, &rgba, None, (0, 0)).unwrap();

    let pts = [
        RibbonPoint {
            pos: Vec2::new(8.0, 16.0),
            width: 10.0,
            color: Color::WHITE,
            u: 0.0,
        },
        RibbonPoint {
            pos: Vec2::new(28.0, 16.0),
            width: 10.0,
            color: Color::WHITE,
            u: 0.5,
        },
        RibbonPoint {
            pos: Vec2::new(48.0, 16.0),
            width: 10.0,
            color: Color::WHITE,
            u: 1.0,
        },
    ];
    {
        let mut f = begin_top_left(&mut h);
        f.ribbon(&pts).sprite(tex);
    }
    h.render();
    let img = h.renderer.read_final();

    // v=0 is top (y=11..15), v=1 is bottom (y=16..20); u<0.5 is left (x=8..27), u>=0.5 is right (x=28..47)
    assert_eq!(at(&img, 14, 13), [255, 0, 0], "top-left quadrant samples red");
    assert_eq!(at(&img, 40, 13), [0, 255, 0], "top-right quadrant samples green");
    assert_eq!(at(&img, 14, 18), [0, 0, 255], "bottom-left quadrant samples blue");
    assert_eq!(at(&img, 40, 18), [255, 255, 0], "bottom-right quadrant samples yellow");
}

#[test]
fn depth_ordering_with_sprites_and_layer_parallax() {
    let mut h = make_headless(48, 24);
    let green_rgba: Vec<u8> = (0..12 * 12).flat_map(|_| [0, 255, 0, 255]).collect();
    let green_sprite = h.renderer.add_sprite(12, 12, &green_rgba, None, (0, 0)).unwrap();

    // Parallax layer 20 moves at half camera speed.
    h.renderer.set_layer(
        20,
        LayerCfg {
            parallax: Vec2::new(0.5, 0.5),
            ..Default::default()
        },
    );

    {
        let mut f = begin_top_left(&mut h);
        // Sprite at (10..22, 6..18) on layer 10, order 5
        f.sprite(green_sprite, Vec2::new(10.0, 6.0)).layer(10).order(5);
        // Red rect BEHIND sprite (layer 5) covering (6..16, 8..16)
        f.rect(Vec2::new(6.0, 8.0), Vec2::new(10.0, 8.0), Color::hex(0xff0000)).layer(5);
        // Blue rect IN FRONT of sprite (layer 15) covering (16..26, 8..16)
        f.rect(Vec2::new(16.0, 8.0), Vec2::new(10.0, 8.0), Color::hex(0x0000ff)).layer(15);
        // Yellow rect on SAME layer 10, lower order 2 -> behind sprite
        f.rect(Vec2::new(12.0, 6.0), Vec2::new(4.0, 4.0), Color::hex(0xffff00)).layer(10).order(2);
    }
    h.render();
    let img = h.renderer.read_final();

    assert_eq!(at(&img, 8, 12), [255, 0, 0], "red exposed outside sprite");
    assert_eq!(at(&img, 12, 12), [0, 255, 0], "sprite hides behind red rect");
    assert_eq!(at(&img, 14, 7), [0, 255, 0], "sprite hides lower-order yellow rect on same layer");
    assert_eq!(at(&img, 18, 12), [0, 0, 255], "higher-layer blue rect covers sprite");

    // Verify parallax on layer 20: shift camera by +20 in x, so world rect at x=20 moves only -10 on screen instead of -20.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(44.0, 12.0)); // top-left = (20, 0), origin = (12, -8), scroll = floor((12, -8)*0.5 + 0.5) = (6, -4)
        f.rect(Vec2::new(20.0, 8.0), Vec2::new(6.0, 6.0), Color::hex(0x00ffff)).layer(20);
    }
    h.render();
    let img2 = h.renderer.read_final();
    // Internal x = 20 - 6 = 14 -> virtual x = 14 - guard(8) = 6 (spans 6..12)
    // Internal y = 8 - (-4) = 12 -> virtual y = 12 - guard(8) = 4 (spans 4..10)
    assert_eq!(at(&img2, 8, 6), [0, 255, 255], "parallax rect landed at half-scroll position");
    assert_eq!(at(&img2, 2, 6), [0, 0, 0], "not at full-scroll position");
}

#[test]
fn emissive_ribbon_emits_radiance_cascades_gi() {
    let mut h = make_headless(64, 48);
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::BLACK;

    let render_scene = |h: &mut Headless, gi: Gi| -> (u32, u32, Vec<u8>) {
        h.renderer.settings.gi = gi;
        let pts = [
            RibbonPoint {
                pos: Vec2::new(14.0, 10.0),
                width: 4.0,
                color: Color::hex(0xff8020),
                u: 0.0,
            },
            RibbonPoint {
                pos: Vec2::new(14.0, 38.0),
                width: 4.0,
                color: Color::hex(0xff8020),
                u: 1.0,
            },
        ];
        {
            let mut f = begin_top_left(h);
            // Lit grey wall spanning the right side (no direct lights anywhere!)
            f.rect(Vec2::new(20.0, 8.0), Vec2::new(36.0, 32.0), Color::hex(0xc0c0c0)).layer(1);
            // Bright emissive ribbon to the left of the wall
            f.ribbon(&pts).layer(2).emissive(3.0);
        }
        h.render();
        h.renderer.read_final()
    };

    let no_gi = render_scene(&mut h, Gi::Off);
    let with_gi = render_scene(&mut h, Gi::radiance_cascades());

    // Without GI, the lit wall receives zero light (black)
    assert_eq!(at(&no_gi, 26, 24), [0, 0, 0], "wall is black without GI or direct lights");
    // With GI, the emissive orange ribbon illuminates the nearby wall warm orange!
    let near = at(&with_gi, 24, 24);
    let far = at(&with_gi, 52, 24);
    assert!(near[0] > 30 && near[0] > near[2], "emissive ribbon GI warms nearby wall: near={near:?}");
    assert!(near[0] > far[0], "GI falls off with distance: near={near:?}, far={far:?}");
}

#[test]
fn casts_shadow_rect_blocks_point_light_via_sdf() {
    let mut h = make_headless(64, 32);
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::BLACK;
    h.renderer.settings.penetration = 0.0;

    {
        let mut f = begin_top_left(&mut h);
        // Lit grey floor across the screen
        f.rect(Vec2::ZERO, Vec2::new(64.0, 32.0), Color::hex(0xc0c0c0)).layer(1);
        // Shadow-casting opaque blocker in the middle (x = 28..34, y = 4..28)
        f.rect(Vec2::new(28.0, 4.0), Vec2::new(6.0, 24.0), Color::hex(0x404040)).layer(5).casts_shadow();
        // Point light on the left side
        f.light(Light::point(Vec2::new(14.0, 16.0), 60.0).color(Color::WHITE).intensity(1.5).shadow(Shadow::Hard));
    }
    h.render();
    let img = h.renderer.read_final();

    let lit_side = at(&img, 20, 16);
    let shadowed_side = at(&img, 46, 16);
    assert!(lit_side[0] > 120, "floor in front of blocker is brightly lit: {lit_side:?}");
    assert!(shadowed_side[0] < 20, "floor behind .casts_shadow() rect is in shadow: {shadowed_side:?}");
}

#[test]
fn translucent_alpha_additive_multiply_and_depth_testing() {
    const GREY: u32 = 0x808080;
    const WALL: u32 = 0x40a040;
    const RED: u32 = 0xff0000;
    const BLUE: u32 = 0x0000ff;

    let mut h = make_headless(64, 24);
    let a = 0.5f32;
    let bg = rgb(GREY);
    let wall = rgb(WALL);
    let red = rgb(RED);
    let blue = rgb(BLUE);

    {
        let mut f = begin_top_left(&mut h);
        // Opaque grey ground on layer 1
        f.rect(Vec2::ZERO, Vec2::new(64.0, 24.0), Color::hex(GREY)).layer(1);
        // Opaque wall on layer 10 covering left half (x=6..10) of the Alpha rect
        f.rect(Vec2::new(6.0, 0.0), Vec2::new(4.0, 24.0), Color::hex(WALL)).layer(10);

        // Alpha translucent rect on layer 5 (x=6..18, y=6..18)
        f.rect(Vec2::new(6.0, 6.0), Vec2::new(12.0, 12.0), Color::hex(RED)).layer(5).opacity(a).translucent(Blend::Alpha);
        // Additive translucent rect on layer 5 (x=24..36, y=6..18)
        f.rect(Vec2::new(24.0, 6.0), Vec2::new(12.0, 12.0), Color::hex(RED)).layer(5).opacity(a).translucent(Blend::Additive);
        // Multiply translucent rect on layer 5 (x=42..54, y=6..18)
        f.rect(Vec2::new(42.0, 6.0), Vec2::new(12.0, 12.0), Color::hex(BLUE)).layer(5).opacity(a).translucent(Blend::Multiply);
    }
    h.render();
    let img = h.renderer.read_final();

    // Depth test: left half of Alpha rect is occluded by layer 10 wall
    close(at(&img, 8, 12), wall, "opaque wall in front hides translucent primitive");

    // Alpha blend over grey ground
    let want_alpha: [f32; 3] = std::array::from_fn(|i| red[i] * a + bg[i] * (1.0 - a));
    close(at(&img, 14, 12), want_alpha, "Blend::Alpha");

    // Additive blend over grey ground
    let want_add: [f32; 3] = std::array::from_fn(|i| bg[i] + red[i] * a);
    close(at(&img, 30, 12), want_add, "Blend::Additive");

    // Multiply blend over grey ground
    let want_mul: [f32; 3] = std::array::from_fn(|i| bg[i] * (1.0 + (blue[i] - 1.0) * a));
    close(at(&img, 48, 12), want_mul, "Blend::Multiply");

    // Translucent primitives do NOT write to G-buffer albedo
    let albedo = h.renderer.read_buffer(BufferView::Albedo);
    assert_eq!(at(&albedo, 14, 12), [0x80, 0x80, 0x80], "translucent primitive left albedo untouched");
}

#[test]
fn opaque_opacity_uses_world_anchored_bayer_dither() {
    let mut h = make_headless(32, 16);
    {
        let mut f = begin_top_left(&mut h);
        f.rect(Vec2::ZERO, Vec2::new(32.0, 16.0), Color::hex(0x404040)).layer(1);
        f.rect(Vec2::new(8.0, 4.0), Vec2::new(8.0, 8.0), Color::hex(0xff0000)).layer(5).opacity(0.5);
    }
    h.render();
    let img = h.renderer.read_final();

    let mut red_count = 0;
    let mut bg_count = 0;
    for y in 4..12 {
        for x in 8..16 {
            match at(&img, x, y) {
                [255, 0, 0] => red_count += 1,
                [0x40, 0x40, 0x40] => bg_count += 1,
                other => panic!("unexpected blended pixel {other:?} in opaque Bayer dither"),
            }
        }
    }
    assert_eq!(red_count, 32, "50% Bayer dither covers half of an 8x8 block");
    assert_eq!(bg_count, 32, "50% Bayer dither leaves half background");
}

#[test]
fn capacity_overflow_drops_cleanly_without_panicking() {
    // Only room for 3 quads (12 verts, 18 indices).
    let cfg = GfxConfig {
        virtual_size: (48, 24),
        guard: 8,
        max_sprites: 32,
        max_particles: 32,
        max_prim_verts: 12,
        max_prim_indices: 18,
        ..Default::default()
    };
    let mut h = Headless::new(cfg, 1).unwrap();
    let poly = [Vec2::new(0.0, 0.0), Vec2::new(6.0, 0.0), Vec2::new(3.0, 6.0)];
    let ribbon_pts = [
        RibbonPoint {
            pos: Vec2::new(0.0, 10.0),
            width: 2.0,
            color: Color::WHITE,
            u: 0.0,
        },
        RibbonPoint {
            pos: Vec2::new(10.0, 10.0),
            width: 2.0,
            color: Color::WHITE,
            u: 1.0,
        },
    ];
    {
        let mut f = begin_top_left(&mut h);
        // 3 rects fit exactly (12 verts, 18 indices)
        f.rect(Vec2::new(2.0, 2.0), Vec2::new(6.0, 6.0), Color::hex(0xff0000));
        f.rect(Vec2::new(10.0, 2.0), Vec2::new(6.0, 6.0), Color::hex(0x00ff00));
        f.rect(Vec2::new(18.0, 2.0), Vec2::new(6.0, 6.0), Color::hex(0x0000ff));
        // Next 6 primitives overflow cleanly without panicking
        f.rect(Vec2::new(26.0, 2.0), Vec2::new(6.0, 6.0), Color::WHITE).layer(2).opacity(0.5);
        f.circle(Vec2::new(36.0, 10.0), 4.0, Color::WHITE).emissive(1.0);
        f.ring(Vec2::new(36.0, 10.0), 4.0, 1.0, Color::WHITE).translucent(Blend::Additive);
        f.line(Vec2::new(0.0, 20.0), Vec2::new(20.0, 20.0), Color::WHITE).width(2.0);
        f.polygon(&poly, Color::WHITE).casts_shadow();
        f.ribbon(&ribbon_pts).sprite(Sprite::WHITE).translucent(Blend::Alpha);
    }
    h.render();
    assert_eq!(h.renderer.dropped(), 6, "all 6 overflowing primitives counted in dropped()");

    let img = h.renderer.read_final();
    assert_eq!(at(&img, 4, 4), [255, 0, 0], "first rect rendered");
    assert_eq!(at(&img, 12, 4), [0, 255, 0], "second rect rendered");
    assert_eq!(at(&img, 20, 4), [0, 0, 255], "third rect rendered");
    assert_eq!(at(&img, 28, 4), [0, 0, 0], "fourth overflowing rect dropped");
}

#[test]
fn gloss_aux_atlas_translucent_lighting_and_empty_frame_skip() {
    let mut h = make_headless(48, 24);
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.02, 0.02, 0.02);

    // 1. Empty frame (0 primitives, 0 translucent sprites) skips Pass 9 completely.
    h.renderer.settings.gpu_timings = true;
    {
        let mut f = begin_top_left(&mut h);
        f.sprite(Sprite::WHITE, Vec2::new(2.0, 2.0)).layer(1);
    }
    h.render();
    h.renderer.flush_gpu_times();
    if let Some(row) = h.renderer.gpu_times.passes().iter().find(|r| r.name == "translucent") {
        assert_eq!(row.ms, 0.0, "Pass 9 skipped when 0 translucent sprites and 0 translucent primitives");
    }

    // 2. Opaque .gloss() writes normal.a (verified via BufferView::Gloss) and aux_atlas gloss/emissive propagates on .sprite() ribbon.
    let rgba = [255u8; 4 * 4];
    let aux = [128u8, 128, 200, pack_aux_alpha(false, 0.75)].repeat(4);
    let aux_sprite = h.renderer.add_sprite(2, 2, &rgba, Some(&aux), (0, 0)).unwrap();
    let ribbon_pts = [
        RibbonPoint {
            pos: Vec2::new(24.0, 12.0),
            width: 6.0,
            color: Color::WHITE,
            u: 0.0,
        },
        RibbonPoint {
            pos: Vec2::new(36.0, 12.0),
            width: 6.0,
            color: Color::WHITE,
            u: 1.0,
        },
    ];
    {
        let mut f = begin_top_left(&mut h);
        // Opaque ground so direct lighting populates `t.light` across the scene.
        f.rect(Vec2::ZERO, Vec2::new(48.0, 24.0), Color::hex(0x202020)).layer(1);
        f.rect(Vec2::new(4.0, 6.0), Vec2::new(10.0, 10.0), Color::WHITE).layer(2).gloss(0.5);
        f.ribbon(&ribbon_pts).layer(2).sprite(aux_sprite);
        // Translucent lit vs unlit rects in a dark scene with a point light on the left
        f.rect(Vec2::new(4.0, 18.0), Vec2::new(10.0, 4.0), Color::WHITE).layer(5).opacity(0.75).translucent(Blend::Alpha);
        f.rect(Vec2::new(34.0, 18.0), Vec2::new(10.0, 4.0), Color::WHITE).layer(5).opacity(0.75).translucent(Blend::Alpha);
        f.rect(Vec2::new(20.0, 18.0), Vec2::new(10.0, 4.0), Color::WHITE)
            .layer(5)
            .opacity(0.75)
            .unlit()
            .translucent(Blend::Alpha);
        f.light(Light::point(Vec2::new(9.0, 20.0), 18.0).intensity(1.5).shadow(Shadow::None));
    }
    h.render();
    let gloss_buf = h.renderer.read_buffer(BufferView::Gloss);
    assert!(
        at(&gloss_buf, 8, 10)[0] >= 100 && at(&gloss_buf, 8, 10)[0] <= 150,
        "rect .gloss(0.5) wrote normal.a: {:?}",
        at(&gloss_buf, 8, 10)
    );
    assert!(at(&gloss_buf, 30, 12)[0] >= 170, "ribbon .sprite() read aux_atlas gloss: {:?}", at(&gloss_buf, 30, 12));

    let img = h.renderer.read_final();
    let lit_near = at(&img, 9, 20)[0];
    let lit_far = at(&img, 39, 20)[0];
    let unlit_mid = at(&img, 25, 20)[0];
    assert!(lit_near > lit_far + 40, "translucent primitive lit near light: near={lit_near}, far={lit_far}");
    assert!(unlit_mid > lit_far + 40, "unlit translucent primitive ignores dark: unlit={unlit_mid}, far={lit_far}");
}

#[cfg(feature = "lua")]
mod lua_draw_tests {
    use super::*;
    use voidlith::headless::HeadlessGame;

    #[derive(Clone)]
    struct TopLeftCamera;

    impl TopLeftCamera {
        fn init(_: &mut Ctx) -> Self {
            TopLeftCamera
        }
    }

    impl Game for TopLeftCamera {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, frame: &mut Frame) {
            let v = frame.virtual_size();
            frame.camera(v * 0.5);
        }
    }

    fn make_lua_game(w: u32, h: u32) -> HeadlessGame<TopLeftCamera> {
        let mut cfg = Config::new("lua draw prims");
        cfg.gfx = GfxConfig {
            virtual_size: (w, h),
            guard: 8,
            max_sprites: 128,
            max_particles: 64,
            ..Default::default()
        };
        let mut game = HeadlessGame::new(&cfg, 1, TopLeftCamera::init).unwrap();
        game.engine.hot_reload.enabled = false;
        game
    }

    fn floating() -> Actor {
        Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }
    }

    #[test]
    fn lua_draw_primitives_lifetime_options_and_cap() {
        let mut h = make_lua_game(64, 32);
        let src = "
            return {
                update = function(self)
                    local n = (self.vars.n or 0)
                    self.vars.n = n + 1
                    if n == 0 then
                        -- Default opts (omitted): white 1px line, ticks = 1
                        assert(draw.line(vec2(4, 2), vec2(12, 2)) == true)
                        -- Explicit 1-tick red line
                        assert(draw.line(vec2(4, 6), vec2(18, 6), { color = 0xff0000, width = 1, layer = 10, ticks = 1 }) == true)
                        -- 2-tick green circle
                        assert(draw.circle(vec2(32, 14), 4, { color = 0x00ff00, layer = 10, ticks = 2 }) == true)
                        -- 3-tick blue ring
                        assert(draw.ring(vec2(50, 14), 6, 2, { color = 0x0000ff, layer = 10, ticks = 3 }) == true)
                        -- 2-tick yellow rect with lighting/material options
                        assert(draw.rect(vec2(4, 18), vec2(10, 8), { color = 0xffff00, layer = 10, ticks = 2, emissive = 1.0, gloss = 0.5, opacity = 1.0, unlit = true, casts_shadow = true }) == true)
                    end
                end,
            }
        ";
        h.engine.scripts.load_source("spawner", src).unwrap();
        h.engine.ctx().spawn_scripted("spawner", floating()).unwrap();

        // Tick 0 -> Frame 0: all 5 primitives visible.
        h.step();
        assert!(h.engine.scripts.take_errors().is_empty());
        assert_eq!(h.engine.fx.active_prims(), 5);
        let f0 = h.engine.renderer.read_final();
        assert_eq!(at(&f0, 8, 2), [255, 255, 255], "default-opts white line on frame 0");
        assert_eq!(at(&f0, 10, 6), [255, 0, 0], "1-tick red line on frame 0");
        assert_eq!(at(&f0, 32, 14), [0, 255, 0], "2-tick green circle on frame 0");
        assert_eq!(at(&f0, 55, 14), [0, 0, 255], "3-tick blue ring perimeter on frame 0");
        assert_eq!(at(&f0, 50, 14), [0, 0, 0], "ring center is hollow");
        let rect_px = at(&f0, 8, 22);
        assert!(rect_px[0] == 255 && rect_px[1] == 255 && rect_px[2] > 0, "2-tick emissive yellow rect glows on frame 0: {rect_px:?}");
        let gloss0 = h.engine.renderer.read_buffer(BufferView::Gloss);
        assert!(
            at(&gloss0, 8, 22)[0] >= 100 && at(&gloss0, 8, 22)[0] <= 150,
            "Lua gloss=0.5 propagated to G-buffer: {:?}",
            at(&gloss0, 8, 22)
        );

        // Tick 1 -> Frame 1: both 1-tick lines vanished; circle, rect, ring remain.
        h.step();
        assert_eq!(h.engine.fx.active_prims(), 3);
        let f1 = h.engine.renderer.read_final();
        assert_eq!(at(&f1, 8, 2), [0, 0, 0], "default 1-tick line vanished on frame 1");
        assert_eq!(at(&f1, 10, 6), [0, 0, 0], "explicit 1-tick line vanished on frame 1");
        assert_eq!(at(&f1, 32, 14), [0, 255, 0], "2-tick circle persists on frame 1");
        assert_eq!(at(&f1, 55, 14), [0, 0, 255], "3-tick ring persists on frame 1");
        assert_eq!(at(&f1, 8, 22), rect_px, "2-tick emissive rect persists on frame 1");

        // Tick 2 -> Frame 2: circle & rect vanished; 3-tick ring still visible.
        h.step();
        assert_eq!(h.engine.fx.active_prims(), 1);
        let f2 = h.engine.renderer.read_final();
        assert_eq!(at(&f2, 32, 14), [0, 0, 0], "2-tick circle vanished on frame 2");
        assert_eq!(at(&f2, 8, 22), [0, 0, 0], "2-tick rect vanished on frame 2");
        assert_eq!(at(&f2, 55, 14), [0, 0, 255], "3-tick ring persists on frame 2");

        // Tick 3 -> Frame 3: ring vanished; queue completely empty.
        h.step();
        assert_eq!(h.engine.fx.active_prims(), 0);
        let f3 = h.engine.renderer.read_final();
        assert_eq!(at(&f3, 55, 14), [0, 0, 0], "3-tick ring vanished on frame 3");
        assert!(h.engine.scripts.take_errors().is_empty());

        // MAX_SCRIPT_PRIMS cap test: overflow drops cleanly without panicking or Lua errors.
        let flood_src = format!(
            "return {{
                update = function(self)
                    if self.vars.done then return end
                    self.vars.done = true
                    local ok, dropped = 0, 0
                    for i = 1, {} do
                        if draw.rect(vec2(1, 1), vec2(2, 2), {{ color = 0xff00ff, ticks = 1 }}) then
                            ok += 1
                        else
                            dropped += 1
                        end
                    end
                    self.vars.ok = ok
                    self.vars.dropped = dropped
                end
            }}",
            MAX_SCRIPT_PRIMS + 40
        );
        h.engine.scripts.load_source("flooder", &flood_src).unwrap();
        let flooder = h.engine.ctx().spawn_scripted("flooder", floating()).unwrap();
        h.step();
        assert!(h.engine.scripts.take_errors().is_empty());
        assert_eq!(h.engine.fx.active_prims(), MAX_SCRIPT_PRIMS, "capped at MAX_SCRIPT_PRIMS");
        // Verify Lua saw exact ok/dropped counts via a second actor checking flooder's vars.
        let bit = h.engine.actors.tag("flood");
        h.engine.actors.get_mut(flooder).unwrap().tags |= bit;
        let check_src = format!(
            "return {{
                update = function(self)
                    local f = world.find('flood')[1]
                    assert(f.vars.ok == {} and f.vars.dropped == 40)
                end
            }}",
            MAX_SCRIPT_PRIMS
        );
        h.engine.scripts.load_source("checker", &check_src).unwrap();
        h.engine.ctx().spawn_scripted("checker", floating()).unwrap();
        h.step();
        let errs = h.engine.scripts.take_errors();
        assert!(errs.is_empty(), "cap assertion failed: {errs:?}");
        assert_eq!(h.engine.fx.active_prims(), 0, "capped prims expired on next tick");
    }

    #[test]
    fn lua_draw_primitives_snapshot_rewind_and_replay_determinism() {
        let mut h = make_lua_game(64, 32);
        let src = "
            local colors = { 0xff3030, 0x30ff30, 0x3080ff, 0xffe030 }
            return {
                update = function(self)
                    local t = time.tick()
                    local c = colors[(t % 4) + 1]
                    local dur = (t % 4) + 1
                    local x = math.floor(rng.range(4, 52))
                    local y = math.floor(rng.range(4, 24))
                    draw.line(vec2(x, y), vec2(x + 8, y + 3), { color = c, width = 1, layer = 20, ticks = dur })
                    draw.circle(vec2(x, y), 3, { color = colors[((t + 1) % 4) + 1], layer = 21, ticks = dur })
                    draw.ring(vec2(58 - x * 0.5, y), 5, 2, { color = colors[((t + 2) % 4) + 1], layer = 22, ticks = dur })
                    draw.rect(vec2(x * 0.5, y), vec2(5, 4), { color = colors[((t + 3) % 4) + 1], layer = 23, ticks = dur })
                end,
            }
        ";
        h.engine.scripts.load_source("artist", src).unwrap();
        h.engine.ctx().spawn_scripted("artist", floating()).unwrap();

        let mut ring = Rewind::new(40);
        let mut recorded_hashes = Vec::new();
        let mut recorded_frames = Vec::new();

        for _ in 0..32 {
            h.engine.record(&mut ring);
            h.step();
            recorded_hashes.push(h.engine.state_hash());
            recorded_frames.push(h.engine.renderer.read_final().2);
        }
        assert!(h.engine.scripts.take_errors().is_empty());
        assert!(h.engine.fx.active_prims() > 0, "prims active at end of run");
        assert!(recorded_frames[15].iter().any(|&b| b != 0), "rendered frame contains drawn primitives");

        // Rewind to before tick 12 (snapshot taken before step 12 -> state after step 11).
        assert_eq!(h.engine.rewind(&mut ring, 12), Ok(12));
        assert_eq!(h.engine.state_hash(), recorded_hashes[11], "state_hash right after rewind matches tick 12 snapshot");
        h.render();
        assert_eq!(h.engine.renderer.read_final().2, recorded_frames[11], "rendered frame right after rewind is bit-identical");

        // Replay ticks 12..32 and verify bit-identical state_hash AND rendered pixels every single tick.
        for tick in 12..32 {
            h.step();
            assert_eq!(h.engine.state_hash(), recorded_hashes[tick], "state_hash diverged on replay tick {tick}");
            assert_eq!(h.engine.renderer.read_final().2, recorded_frames[tick], "rendered frame diverged on replay tick {tick}");
        }
        assert!(h.engine.scripts.take_errors().is_empty());
    }
}
