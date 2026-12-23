//! Lights binned into tiles (SPEC.md section 9.4): each tile of 16 by 16
//! pixels loops over the lights whose circles reach it, at most 64, instead of every pixel
//! looping over every light. The picture of a scene that fitted the old limit of 64 lights
//! is the same to the last bit, and a scene can hold 1,024.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::BufferView;

const W: u32 = 160;
const H: u32 = 96;

fn renderer(max_lights: usize) -> Headless {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 256, max_particles: 64, max_lights, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let s = &mut h.renderer.settings;
    s.lighting = true;
    s.ambient = Color::linear(0.03, 0.03, 0.04);
    s.sky_top = Color::BLACK;
    s.sky_bottom = Color::BLACK;
    // Rock: a floor, two pillars and a shelf that cast shadows, on a pale back wall.
    let t = h.world.create_terrain(W + 16, H + 16, Vec2::new(-8.0, -8.0), 10);
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32 - 8, y as i32 - 8);
        let rock = y >= 80 || ((40..46).contains(&x) && y >= 40) || ((110..118).contains(&x) && y >= 30) || ((60..100).contains(&x) && (50..54).contains(&y));
        rock.then_some(([120, 110, 100, 255], Material::Rock))
    });
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([170, 170, 180]));
    h
}

/// The `k`th of the scene's lights: spread over the screen in a hashed pattern, with a
/// radius from 10 to 120, one of six colours and each kind of shadow.
fn light(k: u32) -> Light {
    let h = |s: u32| ((k.wrapping_mul(2_654_435_761) ^ s.wrapping_mul(40_503)) >> 7) % 1000;
    let pos = Vec2::new(h(1) as f32 / 1000.0 * W as f32, h(2) as f32 / 1000.0 * 78.0);
    let radius = 10.0 + h(3) as f32 / 1000.0 * 110.0;
    let colours = [0xffd090, 0x90c0ff, 0xff8060, 0x80ff90, 0xffffff, 0xd080ff];
    let shadow = [Shadow::None, Shadow::Hard, Shadow::Soft(4.0), Shadow::Soft(12.0)][(k % 4) as usize];
    Light::point(pos, radius).color(Color::hex(colours[(k % 6) as usize])).intensity(0.25 + h(4) as f32 / 4000.0).shadow(shadow)
}

fn draw(h: &mut Headless, lights: u32) -> ((u32, u32, Vec<u8>), (u32, u32, Vec<u8>)) {
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    for k in 0..lights {
        f.light(light(k));
    }
    drop(f);
    h.render();
    (h.renderer.read_final(), h.renderer.read_buffer(BufferView::Light))
}

/// The golden image's pixels, compared exactly: no tolerance.
fn same_as(path: &str, img: &(u32, u32, Vec<u8>)) {
    if !std::path::Path::new(path).exists() {
        voidlith::headless::save_png(path, img.0, img.1, &img.2).unwrap();
        eprintln!("wrote {path}");
        return;
    }
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut want = vec![0u8; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut want).unwrap();
    let differ = want.chunks_exact(4).zip(img.2.chunks_exact(4)).filter(|(a, b)| a != b).count();
    assert_eq!(differ, 0, "{differ} pixels differ from {path}");
}

#[test]
fn sixty_four_lights_light_the_scene_exactly_as_before_binning() {
    // The goldens were made by the per-pixel loop over every light, before lights were binned by tile.
    let mut h = renderer(64);
    let (final_img, light) = draw(&mut h, 64);
    same_as("tests/golden/light_tiles_final.png", &final_img);
    same_as("tests/golden/light_tiles_light.png", &light);
}

#[test]
fn a_thousand_lights_are_all_drawn_and_a_crowded_tile_keeps_its_first_sixty_four() {
    let mut h = renderer(1024);
    let (img, _) = draw(&mut h, 1000);
    assert_eq!(h.renderer.dropped(), 0, "no light was refused");
    std::fs::create_dir_all("target/shots/58a").unwrap();
    voidlith::headless::save_png("target/shots/58a/thousand_lights.png", img.0, img.1, &img.2).unwrap();
    // A thousand lights of radius 10 to 120 crowd every tile past 64.
    assert!(h.renderer.light_tile_overflow() > 0);
    // Brighter than with 64, everywhere the lights reach.
    let mut h64 = renderer(1024);
    let (img64, _) = draw(&mut h64, 64);
    let sum = |i: &(u32, u32, Vec<u8>)| i.2.iter().map(|&b| b as u64).sum::<u64>();
    assert!(sum(&img) > sum(&img64), "a thousand lights light more than 64");
    assert_eq!(h64.renderer.light_tile_overflow(), 0, "64 lights fit every tile");
}

#[test]
fn a_light_reaches_exactly_the_tiles_its_circle_touches() {
    // One small light: the light buffer changes only within its radius of it.
    let mut h = renderer(1024);
    let (_, dark) = draw(&mut h, 0);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    // On a tile corner: internal pixel (8 + 24, 8 + 24) = (32, 32). The light buffer as read
    // back is the view, without the guard band, so there it is at (24, 24).
    f.light(Light::point(Vec2::new(24.0, 24.0), 12.0).shadow(Shadow::None));
    drop(f);
    h.render();
    let lit = h.renderer.read_buffer(BufferView::Light);
    let (w, hh) = (lit.0 as i32, lit.1 as i32);
    let mut quarters = [0; 4];
    for y in 0..hh {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            if lit.2[i..i + 3] != dark.2[i..i + 3] {
                quarters[(x >= 24) as usize + 2 * (y >= 24) as usize] += 1;
                let d = Vec2::new(x as f32 + 0.5 - 24.0, y as f32 + 0.5 - 24.0).length();
                assert!(d < 12.5, "light at {x},{y}, {d} from the light");
            }
        }
    }
    // Lit alike in all four tiles that meet at its corner.
    assert!(quarters.iter().all(|&q| q > 80), "pixels lit in each quarter: {quarters:?}");
}
