//! Spot lights, directional lights and gradient ambient light (SPEC.md section 9.4): a spot shines in a cone with a soft edge, a directional light shines over the
//! whole view and its shadows reach across it, and ambient light can be a vertical gradient.

mod common;

use common::assert_golden;
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::BufferView;

const W: u32 = 160;
const H: u32 = 96;
const ROCK: [u8; 4] = [120, 110, 100, 255];

fn renderer(rock: impl Fn(i32, i32) -> bool) -> Headless {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let s = &mut h.renderer.settings;
    s.lighting = true;
    s.ambient = Color::linear(0.02, 0.02, 0.03);
    s.sky_top = Color::BLACK;
    s.sky_bottom = Color::BLACK;
    let t = h.world.create_terrain(W + 16, H + 16, Vec2::new(-8.0, -8.0), 10);
    t.generate_materials(|x, y| rock(x as i32 - 8, y as i32 - 8).then_some((ROCK, Material::Rock)));
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([180, 180, 190]));
    h
}

fn draw(h: &mut Headless, lights: &[Light]) -> (u32, u32, Vec<u8>) {
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    for &l in lights {
        f.light(l);
    }
    drop(f);
    h.render();
    h.renderer.read_final()
}

/// The light at a view pixel, as the sum of the light buffer's three channels.
fn light_at(h: &Headless, x: u32, y: u32) -> u32 {
    let (w, _, px) = h.renderer.read_buffer(BufferView::Light);
    let i = ((y * w + x) * 4) as usize;
    px[i] as u32 + px[i + 1] as u32 + px[i + 2] as u32
}

/// A room on the left with a doorway in its right wall (x 70..74, open from y 50 to 74),
/// a floor at 74, and a spot inside shining right, a little down, through the door.
fn doorway() -> Headless {
    renderer(|x, y| y >= 74 || ((70..74).contains(&x) && !(50..74).contains(&y)) || y < 6)
}

fn spot() -> Light {
    Light::spot(Vec2::new(40.0, 60.0), 130.0, Vec2::new(1.0, 0.12), 0.3).color(Color::hex(0xffe0a0)).intensity(1.4)
}

#[test]
fn golden_a_spot_light_through_a_doorway() {
    let mut h = doorway();
    let img = draw(&mut h, &[spot()]);
    std::fs::create_dir_all("target/shots/58b").unwrap();
    voidlith::headless::save_png("target/shots/58b/spot_through_a_doorway.png", img.0, img.1, &img.2).unwrap();
    assert_golden("tests/golden/light_spot_doorway.png", img.0, img.1, &img.2);
}

#[test]
fn a_spot_lights_its_cone_and_nothing_behind_or_beside_it() {
    let mut h = doorway();
    draw(&mut h, &[]);
    let dark = light_at(&h, 100, 68);
    draw(&mut h, &[spot()]);
    // Through the door, on its axis: lit.
    assert!(light_at(&h, 100, 68) > dark + 100, "through the door: {} against {dark}", light_at(&h, 100, 68));
    // Behind the spot, and well outside its cone above and below the axis inside the room: dark.
    for (x, y) in [(20, 58), (44, 20), (44, 72)] {
        assert_eq!(light_at(&h, x, y), dark, "outside the cone at {x},{y}");
    }
    // Beyond the wall above the door: the wall's shadow.
    assert_eq!(light_at(&h, 100, 30), dark, "behind the wall above the door");
    // The edge fades, not cut at once: a spot that fades over its whole angle takes many
    // values along a line across its cone.
    draw(&mut h, &[spot().edge(1.0)]);
    let across: std::collections::BTreeSet<u32> = (52..=72).map(|y| light_at(&h, 64, y)).collect();
    assert!(across.len() > 6, "a soft edge: {across:?}");
}

/// Hills and posts on a floor, under a low sun from the left.
fn hills() -> Headless {
    renderer(|x, y| y >= 78 || ((30..34).contains(&x) && y >= 50) || ((90..96).contains(&x) && y >= 60) || ((y - 78) * (y - 78) + (x - 130) * (x - 130) < 120 && y < 78))
}

fn sun() -> Light {
    Light::directional(Vec2::new(1.0, 0.3)).color(Color::hex(0xffd8a0)).intensity(0.9)
}

#[test]
fn golden_a_low_sun_casting_long_shadows() {
    let mut h = hills();
    let img = draw(&mut h, &[sun()]);
    voidlith::headless::save_png("target/shots/58b/low_sun.png", img.0, img.1, &img.2).unwrap();
    assert_golden("tests/golden/light_low_sun.png", img.0, img.1, &img.2);
}

#[test]
fn a_directional_light_lights_the_whole_view_and_its_shadows_reach_far() {
    let mut h = hills();
    draw(&mut h, &[]);
    let dark = light_at(&h, 10, 40);
    draw(&mut h, &[sun()]);
    // Lit everywhere in the open, alike, however far from anything.
    let open = light_at(&h, 10, 20);
    assert!(open > dark + 100 && light_at(&h, 150, 10) == open, "the sun is the same everywhere in the open");
    // The post at x 30..34, 28 pixels high, throws its shadow down and to the right along the
    // sun's rays (3 across for every 1 down): 60 pixels on, just over the floor, it is dark.
    assert_eq!(light_at(&h, 88, 70), dark, "in the post's long shadow");
    assert_eq!(light_at(&h, 20, 70), open, "in the sun on the post's near side");
    // The light reaches every tile: it is not cut at a tile's edge.
    let row: Vec<u32> = (0..W).map(|x| light_at(&h, x, 8)).collect();
    assert!(row.iter().all(|&v| v == open), "the top row is lit alike");
}

#[test]
fn ambient_light_can_be_a_vertical_gradient() {
    let mut h = renderer(|_, _| false);
    h.renderer.settings.ambient = Color::linear(0.6, 0.6, 0.7);
    draw(&mut h, &[]);
    let flat = (light_at(&h, 80, 4), light_at(&h, 80, 90));
    assert_eq!(flat.0, flat.1, "flat by default");
    h.renderer.settings.ambient_bottom = Some(Color::linear(0.05, 0.05, 0.05));
    draw(&mut h, &[]);
    let (top, middle, bottom) = (light_at(&h, 80, 0), light_at(&h, 80, 48), light_at(&h, 80, 95));
    assert!(top + 12 >= flat.0 && top > middle && middle > bottom, "{top} {middle} {bottom}, flat {}", flat.0);
}

#[test]
fn light_bands_apply_to_spots_and_directional_light() {
    for lights in [vec![spot()], vec![sun()]] {
        let mut h = doorway();
        h.renderer.settings.light_bands = 3.0;
        draw(&mut h, &lights);
        let (w, hh, px) = h.renderer.read_buffer(BufferView::Light);
        let mut peaks = std::collections::BTreeSet::new();
        for i in 0..(w * hh) as usize {
            peaks.insert(px[i * 4].max(px[i * 4 + 1]).max(px[i * 4 + 2]));
        }
        assert!(peaks.len() <= 6, "banded to a few levels: {peaks:?}");
    }
}
