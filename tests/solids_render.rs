//! Moving Solids on the screen (SPEC.md sections 9.2 and 15.3): drawn at their whole-pixel
//! places on their layer, boxes in a colour and pixel shapes in their own pixels; they stop
//! light, the lights' shadows and the global illumination's, and GPU particles. These tests
//! need a GPU.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::Gi;
use voidlith::gfx::particles::{ParticleKind, Spawn};
use voidlith::sim::actors::Actors;
use voidlith::world::solids::SolidPixel;
use voidlith::world::terrain::FragmentSettings;

const BLACK: [u8; 3] = [0, 0, 0];
const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];

fn headless(w: u32, h: u32) -> Headless {
    Headless::new(GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() }, 1).unwrap()
}

fn draw(h: &mut Headless, extra: impl FnOnce(&mut Frame)) {
    let (w, hgt) = h.renderer.cfg.virtual_size;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(w as f32 * 0.5, hgt as f32 * 0.5));
    extra(&mut f);
    h.render();
}

fn at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn step(h: &mut Headless, n: u32) {
    let mut actors = Actors::new(1);
    for _ in 0..n {
        h.world.step_solids(&mut actors);
    }
}

fn box_pixels(img: &(u32, u32, Vec<u8>), colour: [u8; 3]) -> Vec<(u32, u32)> {
    (0..img.1).flat_map(|y| (0..img.0).map(move |x| (x, y))).filter(|&(x, y)| at(img, x, y) == colour).collect()
}

/// A shape 100 pixels wide, so its rows span two mask words, with three colours in a pattern.
fn pattern(x: u32, y: u32) -> Option<SolidPixel> {
    if (x * 7 + y * 3) % 5 == 0 {
        return None;
    }
    let rgba = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]][((x + 2 * y) % 3) as usize];
    Some(SolidPixel { rgba, material: Material::Rock })
}

#[test]
fn a_box_draws_in_its_colour_on_exactly_its_pixels_and_moves_a_whole_pixel_at_a_time() {
    let mut h = headless(64, 32);
    let id = h.world.solids.add_box(IVec2::new(10, 5), UVec2::new(8, 4)).unwrap();
    h.world.solids.set_color(id, RED);
    draw(&mut h, |_| {});
    let img = h.renderer.read_final();
    let want: Vec<(u32, u32)> = (5..9).flat_map(|y| (10..18).map(move |x| (x, y))).collect();
    assert_eq!(box_pixels(&img, RED), want);
    assert_eq!(at(&img, 9, 5), BLACK);
    assert_eq!(at(&img, 18, 8), BLACK);

    // 0.75 pixel a tick: the picture holds still between whole pixels and jumps by one.
    h.world.solids.set_velocity(id, Vec2::new(0.75, 0.0));
    let mut seen = Vec::new();
    for _ in 0..4 {
        step(&mut h, 1);
        draw(&mut h, |_| {});
        let img = h.renderer.read_final();
        let px = box_pixels(&img, RED);
        let pos = h.world.solids.get(id).unwrap().pos;
        assert_eq!(px, (5..9).flat_map(|y| (pos.x as u32..pos.x as u32 + 8).map(move |x| (x, y))).collect::<Vec<_>>(), "drawn where it is");
        seen.push(pos.x);
    }
    assert_eq!(seen, [10, 11, 12, 13]);
}

#[test]
fn a_pixel_shape_draws_its_own_pixels_and_leaves_the_rest_of_its_box_clear() {
    let mut h = headless(128, 24);
    let at0 = IVec2::new(9, 4);
    let id = h.world.solids.add_pixels_with(at0, UVec2::new(100, 12), pattern).unwrap();
    draw(&mut h, |_| {});
    let img = h.renderer.read_final();
    for y in 0..24u32 {
        for x in 0..128u32 {
            let (lx, ly) = (x as i32 - at0.x, y as i32 - at0.y);
            let want = if (0..100).contains(&lx) && (0..12).contains(&ly) { pattern(lx as u32, ly as u32).map_or(BLACK, |p| [p.rgba[0], p.rgba[1], p.rgba[2]]) } else { BLACK };
            assert_eq!(at(&img, x, y), want, "pixel ({x}, {y})");
        }
    }
    assert!(h.world.solids.get(id).unwrap().pixels > 600);
}

#[test]
fn a_sprites_opaque_pixels_draw_as_the_sprite_does() {
    let mut h = headless(32, 16);
    let image: Vec<u8> = (0..6 * 5).flat_map(|i| if i % 4 == 1 { [0, 0, 0, 0] } else { [10 + i as u8 * 8, 200, 90, 255] }).collect();
    h.world.solids.add_pixels(IVec2::new(4, 3), 6, 5, &image).unwrap();
    draw(&mut h, |_| {});
    let solid = h.renderer.read_final();
    let mut h2 = headless(32, 16);
    let sprite2 = h2.renderer.sprite_from_rgba(6, 5, &image, (0, 0));
    draw(&mut h2, |f| {
        f.sprite(sprite2, Vec2::new(4.0, 3.0));
    });
    assert_eq!(solid, h2.renderer.read_final());
}

#[test]
fn a_solid_draws_on_its_layer_between_the_things_above_and_below_it() {
    let mut h = headless(32, 16);
    let id = h.world.solids.add_box(IVec2::new(4, 4), UVec2::new(10, 6)).unwrap();
    h.world.solids.set_color(id, RED);
    let mid = h.world.solids.get(id).unwrap();
    assert_eq!(mid.layer, 0);
    h.world.solids.set_layer(id, 5);
    draw(&mut h, |f| {
        f.rect(Vec2::new(0.0, 0.0), Vec2::new(32.0, 16.0), Color::hex(0x00ff00)).layer(3);
        f.rect(Vec2::new(10.0, 0.0), Vec2::new(3.0, 16.0), Color::hex(0x0000ff)).layer(8);
    });
    let img = h.renderer.read_final();
    assert_eq!(at(&img, 5, 5), RED, "above the layer under it");
    assert_eq!(at(&img, 11, 5), BLUE, "under the layer above it");
    assert_eq!(at(&img, 20, 5), GREEN);

    h.world.solids.set_layer(id, 1);
    draw(&mut h, |f| {
        f.rect(Vec2::new(0.0, 0.0), Vec2::new(32.0, 16.0), Color::hex(0x00ff00)).layer(3);
    });
    assert_eq!(at(&h.renderer.read_final(), 5, 5), GREEN, "under the layer above it");
}

#[test]
fn a_solid_far_from_the_origin_still_draws_on_the_exact_pixel() {
    let mut h = headless(32, 16);
    let far = 1 << 23;
    let id = h.world.solids.add_box(IVec2::new(far + 6, 3), UVec2::new(5, 5)).unwrap();
    h.world.solids.set_color(id, BLUE);
    let (w, _) = h.renderer.cfg.virtual_size;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(far as f32 + w as f32 * 0.5, 8.0));
    h.render();
    let img = h.renderer.read_final();
    assert_eq!(box_pixels(&img, BLUE), (3..8).flat_map(|y| (6..11).map(move |x| (x, y))).collect::<Vec<_>>());
}

fn lit_scene(h: &mut Headless) {
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::BLACK;
    h.renderer.settings.penetration = 0.0;
}

#[test]
fn a_solid_casts_a_shadow_from_a_direct_light() {
    let mut h = headless(64, 32);
    lit_scene(&mut h);
    let id = h.world.solids.add_box(IVec2::new(28, 4), UVec2::new(6, 24)).unwrap();
    h.world.solids.set_layer(id, 5);
    let scene = |f: &mut Frame| {
        f.rect(Vec2::ZERO, Vec2::new(64.0, 32.0), Color::hex(0xc0c0c0)).layer(1);
        f.light(Light::point(Vec2::new(14.0, 16.0), 60.0).color(Color::WHITE).intensity(1.5).shadow(Shadow::Hard));
    };
    draw(&mut h, scene);
    let img = h.renderer.read_final();
    assert!(at(&img, 20, 16)[0] > 120, "lit in front: {:?}", at(&img, 20, 16));
    assert!(at(&img, 46, 16)[0] < 20, "dark behind it: {:?}", at(&img, 46, 16));

    // Taking the solid away lights the floor behind it: it was the solid that shadowed it.
    h.world.solids.remove(id);
    draw(&mut h, scene);
    assert!(at(&h.renderer.read_final(), 46, 16)[0] > 60);
}

#[test]
fn the_shadow_of_a_moving_solid_moves_with_it() {
    let mut h = headless(64, 32);
    lit_scene(&mut h);
    let id = h.world.solids.add_box(IVec2::new(28, 13), UVec2::new(4, 6)).unwrap();
    h.world.solids.set_layer(id, 5);
    h.world.solids.set_velocity(id, Vec2::new(0.0, -1.0));
    let scene = |f: &mut Frame| {
        f.rect(Vec2::ZERO, Vec2::new(64.0, 32.0), Color::hex(0xc0c0c0)).layer(1);
        f.light(Light::point(Vec2::new(14.0, 16.0), 60.0).color(Color::WHITE).intensity(1.5).shadow(Shadow::Hard));
    };
    let mut dark_rows = Vec::new();
    for _ in 0..3 {
        draw(&mut h, scene);
        let img = h.renderer.read_final();
        dark_rows.push((0..32).filter(|&y| at(&img, 52, y)[0] < 20).collect::<Vec<u32>>());
        step(&mut h, 6);
    }
    assert!(dark_rows[0].contains(&16), "the shadow starts on the light's row: {dark_rows:?}");
    assert!(!dark_rows[2].contains(&16) && dark_rows[2].iter().all(|y| *y < 16), "six ticks later it has risen: {dark_rows:?}");
    assert!(dark_rows[0] != dark_rows[1] && dark_rows[1] != dark_rows[2], "{dark_rows:?}");
}

#[test]
fn a_solid_casts_a_shadow_in_global_illumination() {
    let mut brightness = [0.0f32; 2];
    for (i, solid) in [false, true].into_iter().enumerate() {
        let mut h = headless(96, 64);
        lit_scene(&mut h);
        let r = &mut h.renderer;
        r.settings.sky_top = Color::BLACK;
        r.settings.sky_bottom = Color::BLACK;
        r.settings.gi = Gi::radiance_cascades();
        if solid {
            let id = h.world.solids.add_box(IVec2::new(46, 10), UVec2::new(4, 44)).unwrap();
            h.world.solids.set_layer(id, 5);
        }
        for _ in 0..4 {
            draw(&mut h, |f| {
                f.rect(Vec2::ZERO, Vec2::new(96.0, 64.0), Color::hex(0xc0c0c0)).layer(1);
                f.rect(Vec2::new(8.0, 28.0), Vec2::new(4.0, 6.0), Color::hex(0xffffff)).layer(2).emissive(4.0);
            });
        }
        let img = h.renderer.read_final();
        brightness[i] = (60..90).flat_map(|x| (24..40).map(move |y| (x, y))).map(|(x, y)| at(&img, x, y)[0] as f32).sum::<f32>() / 480.0;
    }
    assert!(brightness[1] < brightness[0] * 0.6, "behind the solid, GI light falls: {brightness:?}");
}

#[test]
fn a_gpu_particle_stops_against_a_solid_and_falls_on_without_it() {
    let mut rest = [0.0f32; 2];
    for (i, solid) in [false, true].into_iter().enumerate() {
        let mut h = headless(64, 48);
        if solid {
            h.world.solids.add_box(IVec2::new(10, 30), UVec2::new(30, 4)).unwrap();
        }
        h.renderer.particles.set_kind(0, ParticleKind { bounce: 0.0, layer: 20, fade_ticks: 0.0, ..Default::default() });
        h.renderer.particles.spawn(Spawn { pos: Vec2::new(20.5, 5.5), vel: Vec2::ZERO, rgb: [255, 255, 255], life: 100_000.0, kind: 0 });
        for _ in 0..200 {
            h.renderer.sim_steps = 1;
            draw(&mut h, |_| {});
        }
        rest[i] = h.renderer.read_particles()[0].pos.y;
    }
    assert!(rest[0] > 44.0, "with nothing in the way it falls out of the picture: {rest:?}");
    assert!((29.0..30.5).contains(&rest[1]), "it rests on the box's top, row 30: {rest:?}");
}

#[test]
fn a_solid_that_came_and_went_leaves_the_picture_as_it_was() {
    let build = |solid: bool| {
        let mut h = headless(48, 24);
        h.world.create_terrain(48, 24, Vec2::ZERO, 10).generate(|x, y| (y >= 18 || x == 5).then_some([90, 80, 70, 255]));
        if solid {
            let id = h.world.solids.add_box(IVec2::new(100, 100), UVec2::new(4, 4)).unwrap();
            h.world.solids.remove(id);
        }
        draw(&mut h, |_| {});
        h.renderer.read_final()
    };
    assert_eq!(build(false), build(true), "a solid that came and went leaves no mark");
}

/// Makes a terrain the size of the picture out of the pixels `rock` names, cuts it at `cut`
/// and runs three ticks of the solids, so that what hung below the cut is a Fragment. With no
/// gravity it stays in flight where it came loose.
fn cut_loose(h: &mut Headless, rock: impl Fn(u32, u32) -> bool, cut: Vec2) -> SolidId {
    let (w, hgt) = h.renderer.cfg.virtual_size;
    let terrain = h.world.create_terrain(w, hgt, Vec2::ZERO, 5);
    terrain.generate(|x, y| rock(x, y).then_some([150, 110, 70, 255]));
    let mut settings = FragmentSettings::default();
    settings.gravity = 0.0;
    terrain.set_fragments(Some(settings));
    terrain.carve_circle(cut, 1.5, |_| {});
    step(h, 3);
    let fragments: Vec<(SolidId, MovingSolid)> = h.world.solids.iter().collect();
    assert!(fragments.len() == 1 && fragments[0].1.fragment && fragments[0].1.layer == 5, "the cut left one Fragment in flight, on the terrain's layer");
    fragments[0].0
}

#[test]
fn a_fragment_in_flight_casts_a_shadow_from_a_direct_light() {
    let mut h = headless(64, 32);
    lit_scene(&mut h);
    // A bar hanging from the top edge by a stem, between the light and the right half.
    let id = cut_loose(&mut h, |x, y| ((28..34).contains(&x) && (6..28).contains(&y)) || (x == 30 && y < 6), Vec2::new(30.5, 3.0));
    assert!(!h.world.terrain.as_ref().unwrap().solid_at(30, 16), "the bar is no terrain any more");
    let scene = |f: &mut Frame| {
        f.rect(Vec2::ZERO, Vec2::new(64.0, 32.0), Color::hex(0xc0c0c0)).layer(1);
        f.light(Light::point(Vec2::new(14.0, 16.0), 60.0).color(Color::WHITE).intensity(1.5).shadow(Shadow::Hard));
    };
    draw(&mut h, scene);
    let img = h.renderer.read_final();
    assert!(at(&img, 20, 16)[0] > 120, "lit in front: {:?}", at(&img, 20, 16));
    assert!(at(&img, 46, 16)[0] < 20, "dark behind it: {:?}", at(&img, 46, 16));

    // Taking the Fragment away lights the floor behind it: it was the Fragment that shadowed it.
    h.world.solids.remove(id);
    draw(&mut h, scene);
    assert!(at(&h.renderer.read_final(), 46, 16)[0] > 60);
}

#[test]
fn a_gpu_particle_stops_against_a_fragment_in_flight_and_falls_on_without_it() {
    let mut rest = [0.0f32; 2];
    for (i, kept) in [false, true].into_iter().enumerate() {
        let mut h = headless(64, 48);
        // A slab hanging from the top edge by a stem at its right end.
        let id = cut_loose(&mut h, |x, y| ((10..40).contains(&x) && (30..34).contains(&y)) || (x == 38 && y < 30), Vec2::new(38.5, 3.0));
        assert!(!h.world.terrain.as_ref().unwrap().solid_at(20, 30), "the slab is no terrain any more");
        if !kept {
            h.world.solids.remove(id);
        }
        h.renderer.particles.set_kind(0, ParticleKind { bounce: 0.0, layer: 20, fade_ticks: 0.0, ..Default::default() });
        h.renderer.particles.spawn(Spawn { pos: Vec2::new(20.5, 5.5), vel: Vec2::ZERO, rgb: [255, 255, 255], life: 100_000.0, kind: 0 });
        for _ in 0..200 {
            h.renderer.sim_steps = 1;
            draw(&mut h, |_| {});
        }
        rest[i] = h.renderer.read_particles()[0].pos.y;
    }
    assert!(rest[0] > 44.0, "with nothing in the way it falls out of the picture: {rest:?}");
    assert!((29.0..30.5).contains(&rest[1]), "it rests on the Fragment's top, row 30: {rest:?}");
}
