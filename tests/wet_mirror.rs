//! The wet mirror (SPEC.md section 15.5): wet ground shows, dithered, what
//! stands on it or hangs just over it.

use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::sim::weather::Readings;

const ROCK: [u8; 4] = [100, 92, 84, 255];

/// A night scene: a floor at row 70, a glowing lantern sitting just above it at x 40 with a
/// lamp in it, and a figure standing on the floor at x 100 with its feet in the wet band.
fn scene(wetness: f32, detail: f32, weather: bool) -> (u32, u32, Vec<u8>) {
    let cfg = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.04, 0.04, 0.06);
    r.settings.sky_top = Color::hex(0x05060c);
    r.settings.sky_bottom = Color::hex(0x10141f);
    h.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 70).then_some((ROCK, Material::Rock)));
    let lantern = r.sprite_from_rows(&["LLL", "LLL"], &[('L', 0xffd060)], (1, 2));
    let figure = r.sprite_from_rows(&["FFF"; 10], &[('F', 0x60a0e0)], (1, 10));
    r.weather_look.rain.detail = detail;
    if weather {
        r.apply_weather(&mut h.world, Some(&Readings { cover: 0.0, wetness, ..Default::default() }), 0);
    }
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(80.0, 45.0));
    f.sprite(lantern, Vec2::new(40.0, 69.0)).layer(20).emissive(1.0);
    f.light(Light::point(Vec2::new(40.0, 67.0), 30.0).color(Color::hex(0xffd060)).intensity(1.5));
    f.sprite(figure, Vec2::new(100.0, 72.0)).layer(20);
    h.render();
    h.renderer.read_final()
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

/// The pixels of the wet band (rows 70 to 73) under columns `x0..x1` as bright as the
/// glowing lantern, far brighter than lit ground.
fn lantern_in_ground(img: &(u32, u32, Vec<u8>), x0: u32, x1: u32) -> usize {
    (70..74).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| {
        let [r, g, b] = px(img, x, y);
        r as u32 + g as u32 + b as u32 > 600
    }).count()
}

#[test]
fn a_lamp_above_wet_ground_shows_in_the_ground_below_it_and_not_when_dry() {
    let wet = scene(1.0, 1.0, true);
    let dry = scene(0.0, 1.0, true);
    std::fs::create_dir_all("target/shots/42b").unwrap();
    save_png("target/shots/42b/wet_mirror.png", wet.0, wet.1, &wet.2).unwrap();
    save_png("target/shots/42b/dry.png", dry.0, dry.1, &dry.2).unwrap();
    // The lantern is lit above the ground in both.
    assert!(lantern_in_ground(&dry, 39, 42) == 0, "dry ground shows nothing of it");
    let shown = lantern_in_ground(&wet, 39, 42);
    assert!(shown >= 2, "wet ground shows the lantern below it: {shown} pixels");
    // Only below it: the wet ground far from it shows nothing as bright.
    assert_eq!(lantern_in_ground(&wet, 60, 90), 0);
}

#[test]
fn an_actor_standing_on_wet_ground_is_not_mirrored() {
    let wet = scene(1.0, 1.0, true);
    let dry = scene(0.0, 1.0, true);
    // The figure's own pixels, its feet sunk into the wet band, are as they are dry.
    for y in 62..72 {
        for x in 99..102 {
            assert_eq!(px(&wet, x, y), px(&dry, x, y), "the figure at {x},{y}");
        }
    }
}

#[test]
fn the_mirror_does_not_run_at_wetness_0_nor_below_detail_half() {
    let none = scene(0.0, 1.0, false);
    // At wetness 0, nothing of the wet ground runs: the picture without weather.
    assert_eq!(scene(0.0, 1.0, true).2, none.2);
    // Below detail 0.5 the ground darkens but mirrors nothing: the open band is one colour.
    let low = scene(1.0, 0.4, true);
    // (Away from the terrain's edges, where the rim lighting tilts.)
    assert!((70..74).all(|y| (110..150).all(|x| px(&low, x, y) == px(&low, 110, y))), "each row of the band even, darkened");
    assert_eq!(lantern_in_ground(&low, 39, 42), 0);
    // At detail 0.5 and full wetness it mirrors.
    assert!(lantern_in_ground(&scene(1.0, 0.5, true), 39, 42) > 0);
}

