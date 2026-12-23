//! The translucent pass (SPEC.md section 8.7): sprites with soft alpha are
//! drawn after the opaque scene, sorted back to front, depth-tested but not depth-written,
//! lit by the light buffer and blended as alpha, additive or multiply.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::gfx::translucent::Blend;

const W: u32 = 48;
const H: u32 = 24;
const GREY: u32 = 0x808080;
const WALL: u32 = 0x40a040;

struct Scene {
    h: Headless,
    ground: Sprite,
    red: Sprite,
    blue: Sprite,
    wall: Sprite,
}

fn solid(h: &mut Headless, w: u32, hgt: u32, rgb: u32, alpha: u8) -> Sprite {
    let px = [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, alpha];
    let rgba: Vec<u8> = (0..w * hgt).flat_map(|_| px).collect();
    h.renderer.add_sprite(w, hgt, &rgba, None, (0, 0)).unwrap()
}

fn scene(max_translucent: usize) -> Scene {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, max_translucent, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let ground = solid(&mut h, W, H, GREY, 255);
    let red = solid(&mut h, 8, 8, 0xff0000, 255);
    let blue = solid(&mut h, 8, 8, 0x0000ff, 255);
    let wall = solid(&mut h, 4, H, WALL, 255);
    Scene { h, ground, red, blue, wall }
}

fn begin(s: &mut Scene) -> Frame<'_> {
    let mut f = s.h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    f
}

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
    [linear(hex >> 16 & 255), linear(hex >> 8 & 255), linear(hex & 255)]
}

fn close(got: [u8; 3], want: [f32; 3], what: &str) {
    let want = want.map(srgb8);
    let off = got.iter().zip(want).map(|(&g, w)| (g as i32 - w as i32).abs()).max().unwrap();
    assert!(off <= 2, "{what}: got {got:?}, want {want:?}");
}

/// The red square on layer 5 at x 10..18 and the blue one on layer 6 at x 14..22, both at
/// opacity one half, over the grey ground on layer 1; `red_first` says which is recorded first.
fn two_squares(s: &mut Scene, blend: Blend, red_first: bool) -> (u32, u32, Vec<u8>) {
    let (ground, red, blue) = (s.ground, s.red, s.blue);
    let mut f = begin(s);
    f.sprite(ground, Vec2::ZERO).layer(1);
    let draw = |f: &mut Frame, which: bool| {
        if which {
            f.sprite(red, Vec2::new(10.0, 8.0)).layer(5).opacity(0.5).translucent(blend);
        } else {
            f.sprite(blue, Vec2::new(14.0, 8.0)).layer(6).opacity(0.5).translucent(blend);
        }
    };
    draw(&mut f, red_first);
    draw(&mut f, !red_first);
    s.h.render();
    assert_eq!(s.h.renderer.translucent_count(), 2);
    s.h.renderer.read_final()
}

#[test]
fn two_overlapping_sprites_blend_in_depth_order_for_every_mode() {
    let mut s = scene(64);
    let a = 127.0 / 255.0;
    let (bg, red, blue) = (rgb(GREY), rgb(0xff0000), rgb(0x0000ff));
    let mix = |under: [f32; 3], over: [f32; 3], blend: Blend| -> [f32; 3] {
        std::array::from_fn(|i| match blend {
            Blend::Alpha => over[i] * a + under[i] * (1.0 - a),
            Blend::Additive => under[i] + over[i] * a,
            Blend::Multiply => under[i] * (1.0 + (over[i] - 1.0) * a),
        })
    };
    for blend in [Blend::Alpha, Blend::Additive, Blend::Multiply] {
        let want_red = mix(bg, red, blend);
        let want_blue = mix(bg, blue, blend);
        // Red is farther, so it is under blue where they overlap.
        let want_both = mix(mix(bg, red, blend), blue, blend);
        for red_first in [true, false] {
            let img = two_squares(&mut s, blend, red_first);
            let what = |w: &str| format!("{blend:?}, red recorded first {red_first}: {w}");
            close(at(&img, 11, 10), want_red, &what("red alone"));
            close(at(&img, 20, 10), want_blue, &what("blue alone"));
            close(at(&img, 16, 10), want_both, &what("blue over red"));
            close(at(&img, 30, 10), bg, &what("the ground"));
        }
    }
    // Over alpha the order shows: red over blue would be another colour.
    let wrong = mix(mix(bg, blue, Blend::Alpha), red, Blend::Alpha).map(srgb8);
    let img = two_squares(&mut s, Blend::Alpha, false);
    assert_ne!(at(&img, 16, 10), wrong);
}

#[test]
fn soft_alpha_in_the_art_blends_without_dithering() {
    let mut s = scene(64);
    let glow = solid(&mut s.h, 8, 8, 0xffffff, 64);
    let ground = s.ground;
    let mut f = begin(&mut s);
    f.sprite(ground, Vec2::ZERO).layer(1);
    f.sprite(glow, Vec2::new(20.0, 8.0)).layer(3).translucent(Blend::Alpha);
    s.h.render();
    let img = s.h.renderer.read_final();
    let a = 64.0 / 255.0;
    let want = rgb(GREY).map(|c| 1.0 * a + c * (1.0 - a));
    // Every pixel of the square is the same blend: no dither pattern.
    for y in 8..16 {
        for x in 20..28 {
            close(at(&img, x, y), want, &format!("at {x},{y}"));
        }
    }
}

#[test]
fn a_translucent_sprite_behind_an_opaque_one_is_hidden() {
    let mut s = scene(64);
    let (ground, red, wall) = (s.ground, s.red, s.wall);
    let mut f = begin(&mut s);
    f.sprite(ground, Vec2::ZERO).layer(1);
    f.sprite(red, Vec2::new(10.0, 8.0)).layer(5).opacity(0.5).translucent(Blend::Additive);
    // In front of the left half of the square, and behind its right half on a lower layer.
    f.sprite(wall, Vec2::new(10.0, 0.0)).layer(9);
    f.sprite(wall, Vec2::new(15.0, 0.0)).layer(2);
    s.h.render();
    let img = s.h.renderer.read_final();
    let wall_px = rgb(WALL);
    close(at(&img, 11, 10), wall_px, "the wall in front hides the square");
    let a = 127.0 / 255.0;
    let lit_wall: [f32; 3] = std::array::from_fn(|i| wall_px[i] + rgb(0xff0000)[i] * a);
    close(at(&img, 16, 10), lit_wall, "the wall behind shows the square added over it");
    // Between the walls the scene buffers hold the ground: the square wrote nothing there.
    let albedo = s.h.renderer.read_buffer(BufferView::Albedo);
    assert_eq!(at(&albedo, 14, 10), [0x80, 0x80, 0x80], "the square left the scene buffers as they were");
    close(at(&img, 14, 10), std::array::from_fn(|i| rgb(GREY)[i] + rgb(0xff0000)[i] * a), "between the walls, the square over the ground");
}

#[test]
fn a_translucent_sprite_is_lit_by_the_light_where_it_is() {
    let mut s = scene(64);
    let white = solid(&mut s.h, 40, 4, 0xffffff, 255);
    s.h.renderer.settings.lighting = true;
    s.h.renderer.settings.ambient = Color::linear(0.02, 0.02, 0.02);
    let ground = s.ground;
    let draw = |s: &mut Scene, unlit: bool| {
        let mut f = begin(s);
        f.sprite(ground, Vec2::ZERO).layer(1);
        let b = f.sprite(white, Vec2::new(4.0, 10.0)).layer(4).opacity(0.75).translucent(Blend::Alpha);
        if unlit {
            b.unlit();
        }
        f.light(Light::point(Vec2::new(8.0, 12.0), 20.0).intensity(1.5));
        s.h.render();
        s.h.renderer.read_final()
    };
    let lit = draw(&mut s, false);
    let near = at(&lit, 8, 12)[0];
    let far = at(&lit, 40, 12)[0];
    assert!(near > far + 40, "brighter by the light: {near} against {far}");
    let unlit = draw(&mut s, true);
    assert!(at(&unlit, 40, 12)[0] > far + 40, "an unlit translucent sprite ignores the dark");
}

#[test]
fn a_frame_without_translucent_sprites_runs_no_pass_and_looks_the_same() {
    let mut s = scene(64);
    let (ground, red) = (s.ground, s.red);
    let mut f = begin(&mut s);
    f.sprite(ground, Vec2::ZERO).layer(1);
    f.sprite(red, Vec2::new(10.0, 8.0)).layer(5).opacity(0.5);
    s.h.render();
    assert_eq!(s.h.renderer.translucent_count(), 0);
    let dithered = s.h.renderer.read_final();
    // Dithered opacity is untouched: some pixels of the square are red, some grey.
    let row: Vec<[u8; 3]> = (10..18).map(|x| at(&dithered, x, 10)).collect();
    assert!(row.contains(&[255, 0, 0]) && row.contains(&[0x80, 0x80, 0x80]), "{row:?}");
}

#[test]
fn past_the_capacity_a_sprite_is_drawn_opaque_and_counted() {
    let mut s = scene(2);
    let (ground, red) = (s.ground, s.red);
    let mut f = begin(&mut s);
    f.sprite(ground, Vec2::ZERO).layer(1);
    for i in 0..3 {
        // Asking twice for the same sprite takes one place and keeps the last blend.
        f.sprite(red, Vec2::new(2.0 + i as f32 * 12.0, 8.0)).layer(5).translucent(Blend::Multiply).translucent(Blend::Alpha);
    }
    s.h.render();
    assert_eq!(s.h.renderer.translucent_count(), 2);
    assert_eq!(s.h.renderer.dropped(), 1);
    let img = s.h.renderer.read_final();
    // Opacity 1 over alpha covers the ground either way: all three squares show red.
    for x in [4, 16, 28] {
        assert_eq!(at(&img, x, 10), [255, 0, 0], "square at {x}");
    }
}

#[test]
fn with_a_palette_the_blend_is_quantized_onto_it() {
    let mut s = scene(64);
    let palette = [0x000000, 0x404040, 0x808080, 0xc0c0c0, 0xffffff, 0xff0000, 0x800000, 0x0000ff, 0x000080, 0x804080];
    s.h.renderer.set_palette(Some(Palette::from_hex(&palette)));
    let img = two_squares(&mut s, Blend::Alpha, true);
    for p in img.2.chunks(4) {
        let c = (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32;
        assert!(palette.contains(&c), "{c:06x} is not on the palette");
    }
}

/// Pictures: smoke, glows and stained glass over a lit scene.
#[test]
fn pictures_of_the_translucent_pass() {
    let cfg = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 2048, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.12, 0.12, 0.16);
    r.settings.sky_top = Color::hex(0x101828);
    r.settings.sky_bottom = Color::hex(0x2a3a5c);
    let soft = |r: &mut Renderer, size: u32, rgb: u32| {
        let c = size as f32 / 2.0;
        let rgba: Vec<u8> = (0..size * size)
            .flat_map(|i| {
                let (x, y) = ((i % size) as f32 + 0.5 - c, (i / size) as f32 + 0.5 - c);
                let a = (1.0 - (x * x + y * y).sqrt() / c).clamp(0.0, 1.0);
                [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, (a * a * 255.0) as u8]
            })
            .collect();
        r.add_sprite(size, size, &rgba, None, (size as i32 / 2, size as i32 / 2)).unwrap()
    };
    let smoke = soft(r, 24, 0xb0b0b8);
    let glow = soft(r, 20, 0xffa040);
    let glass = r.add_sprite(16, 24, &[[0x60u8, 0xa0, 0xff, 200]; 16 * 24].concat(), None, (0, 0)).unwrap();
    let brick = r.sprite_from_rows(&["bbbm", "bbbm", "mmmm", "bmbb", "bmbb", "mmmm"], &[('b', 0x8a5a3c), ('m', 0x5a3a28)], (0, 0));
    let dir = std::path::Path::new("target/shots/72b");
    std::fs::create_dir_all(dir).unwrap();
    for (n, translucent) in [false, true].into_iter().enumerate() {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(80.0, 45.0));
        for y in 0..16 {
            for x in 0..40 {
                f.sprite(brick, Vec2::new(x as f32 * 4.0, y as f32 * 6.0)).layer(1);
            }
        }
        f.light(Light::point(Vec2::new(40.0, 50.0), 70.0).color(Color::hex(0xffb070)).intensity(1.6));
        for i in 0..6 {
            let p = Vec2::new(28.0 + i as f32 * 6.0, 60.0 - i as f32 * 9.0);
            let b = f.sprite(smoke, p).layer(10 + i).opacity(0.7 - i as f32 * 0.08);
            if translucent {
                b.translucent(Blend::Alpha);
            }
        }
        for (i, x) in [100.0, 122.0, 144.0].into_iter().enumerate() {
            let b = f.sprite(glow, Vec2::new(x, 30.0 + i as f32 * 8.0)).layer(20).unlit();
            if translucent {
                b.translucent(Blend::Additive);
            }
        }
        let b = f.sprite(glass, Vec2::new(70.0, 50.0)).layer(30);
        if translucent {
            b.translucent(Blend::Multiply);
        }
        h.render();
        let img = h.renderer.read_final();
        let name = if n == 0 { "dithered_opacity.png" } else { "translucent_pass.png" };
        voidlith::headless::save_png(dir.join(name), img.0, img.1, &img.2).unwrap();
    }
    assert_eq!(h.renderer.translucent_count(), 10);
}
