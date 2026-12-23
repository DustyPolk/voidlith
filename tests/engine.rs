//! Headless integration tests. They need a GPU adapter (a software one is fine).

use voidlith::assets::{Pivot, load_aseprite};
use voidlith::headless::{Headless, HeadlessGame, save_png};
use voidlith::prelude::*;
use voidlith::gfx::{BufferView, Gi, LayerCfg, Scaling};
use voidlith::gfx::frame::Distort;
use voidlith::gfx::particles::{ParticleKind, Spawn};
use voidlith::world::materials::{MaterialDef, Phase};
use voidlith::tiled::load_tiled;

fn small() -> GfxConfig {
    GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() }
}

/// Pixel of the pixel-exact output image.
fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn brightness(c: [u8; 3]) -> u32 {
    c.iter().map(|&v| v as u32).sum()
}

#[test]
fn sprite_lands_on_the_expected_pixel() {
    let mut h = Headless::new(small(), 1).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0)); // view covers world (0,0)..(64,36)
    f.sprite(Sprite::WHITE, Vec2::new(10.0, 5.0));
    h.render();
    let img = h.renderer.read_final();
    assert_eq!(px(&img, 10, 5), [255, 255, 255]);
    assert_eq!(px(&img, 11, 5), [0, 0, 0]);
    assert_eq!(px(&img, 10, 6), [0, 0, 0]);
}

#[test]
fn layer_decides_overlap_not_draw_order() {
    let mut h = Headless::new(small(), 1).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    // The higher layer is recorded first; it must still end up in front.
    f.sprite(Sprite::WHITE, Vec2::new(4.0, 4.0)).layer(9).tint(Color::rgb8(255, 0, 0));
    f.sprite(Sprite::WHITE, Vec2::new(4.0, 4.0)).layer(3).tint(Color::rgb8(0, 0, 255));
    h.render();
    assert_eq!(px(&h.renderer.read_final(), 4, 4), [255, 0, 0]);
}

#[test]
fn palette_colours_pass_through_and_others_snap() {
    let mut h = Headless::new(small(), 1).unwrap();
    let pal = [0x000000, 0x2f7336, 0xd1401f, 0xffffff];
    h.renderer.set_palette(Some(Palette::from_hex(&pal)));
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    f.sprite(Sprite::WHITE, Vec2::new(1.0, 1.0)).tint(Color::hex(0x2f7336)); // in the palette
    f.sprite(Sprite::WHITE, Vec2::new(3.0, 1.0)).tint(Color::hex(0xd04421)); // close to the red
    h.render();
    let img = h.renderer.read_final();
    assert_eq!(px(&img, 1, 1), [0x2f, 0x73, 0x36]);
    assert_eq!(px(&img, 3, 1), [0xd1, 0x40, 0x1f]);
}

#[test]
fn full_buffers_drop_sprites_without_panicking() {
    let mut h = Headless::new(GfxConfig { max_sprites: 4, ..small() }, 1).unwrap();
    let mut f = h.renderer.begin_frame();
    for i in 0..10 {
        f.sprite(Sprite::WHITE, Vec2::new(i as f32, 0.0));
    }
    h.render();
    assert_eq!(h.renderer.dropped(), 6);
}

#[test]
fn terrain_can_be_carved_and_queried() {
    let mut world = World::new();
    let t = world.create_terrain(64, 64, Vec2::new(100.0, 100.0), 10);
    t.generate(|_, y| (y >= 16).then_some([120, 90, 60, 255]));
    assert!(!t.solid(Vec2::new(110.0, 110.0)));
    assert!(t.solid(Vec2::new(110.0, 120.0)));
    assert!(t.overlaps(Vec2::new(105.0, 110.0), Vec2::new(108.0, 117.0)));
    assert!(!t.overlaps(Vec2::new(105.0, 110.0), Vec2::new(108.0, 116.0)));
    let hit = t.raycast(Vec2::new(130.0, 100.0), Vec2::new(130.0, 160.0)).unwrap();
    assert!((hit.y - 116.0).abs() <= 1.0);

    let mut removed = 0;
    t.carve_circle(Vec2::new(132.0, 132.0), 6.0, |_| removed += 1);
    assert!((100..=125).contains(&removed), "a radius-6 disc is about 113 pixels, got {removed}");
    assert!(!t.solid(Vec2::new(132.0, 132.0)));
    assert!(t.solid(Vec2::new(132.0, 140.0)));

    t.paint_circle(Vec2::new(132.0, 132.0), 2.0, [10, 20, 30, 255]);
    assert!(t.solid(Vec2::new(132.0, 132.0)));
}

#[test]
fn terrain_casts_shadows() {
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.02, 0.02, 0.02);
    let gpu_terrain = h.world.create_terrain(64, 36, Vec2::ZERO, 10);
    // A pillar in the middle of an open room with a back wall everywhere.
    gpu_terrain.generate(|x, y| ((30..34).contains(&x) && (8..28).contains(&y)).then_some([200, 200, 200, 255]));
    gpu_terrain.back_dim = 1.0;
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([200, 200, 200]));

    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    f.light(Light::point(Vec2::new(16.0, 18.0), 60.0).shadow(Shadow::Hard));
    h.render();
    let img = h.renderer.read_final();
    let open = brightness(px(&img, 16, 30)); // same distance from the light, nothing in the way
    let shadowed = brightness(px(&img, 44, 18)); // straight behind the pillar
    let beside = brightness(px(&img, 38, 1)); // behind the pillar's line but with a clear path over its top
    assert!(shadowed * 4 < open, "behind the pillar should be dark: {shadowed} vs {open}");
    assert!(beside > shadowed * 3, "around the pillar should be lit: {beside} vs {shadowed}");
}

#[test]
fn particles_fall_and_come_to_rest_on_terrain() {
    let mut h = Headless::new(small(), 1).unwrap();
    let t = h.world.create_terrain(64, 36, Vec2::ZERO, 10);
    t.generate(|_, y| (y >= 30).then_some([60, 60, 60, 255]));
    h.renderer.particles.set_kind(0, ParticleKind { bounce: 0.0, layer: 20, fade_ticks: 0.0, ..Default::default() });
    h.renderer.particles.spawn(Spawn { pos: Vec2::new(20.5, 5.5), vel: Vec2::ZERO, rgb: [255, 0, 0], life: 100_000.0, kind: 0 });
    for _ in 0..240 {
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        h.render();
    }
    let img = h.renderer.read_final();
    let red: Vec<(u32, u32)> =
        (0..36).flat_map(|y| (0..64).map(move |x| (x, y))).filter(|&(x, y)| px(&img, x, y) == [255, 0, 0]).collect();
    assert_eq!(red.len(), 1, "exactly one particle pixel, found {red:?}");
    assert_eq!(red[0].0, 20);
    assert!((28..=29).contains(&red[0].1), "the particle should rest on the floor at y=30, found {red:?}");
}

#[test]
fn aseprite_file_loads_frames_tags_and_pivot() {
    let mut h = Headless::new(small(), 1).unwrap();
    let sheet = load_aseprite(&mut h.renderer, "tests/assets/blob.aseprite", Pivot::TopLeft).unwrap();
    assert_eq!(sheet.frames.len(), 2);
    assert_eq!(sheet.durations_ms, vec![100, 150]);
    assert_eq!(sheet.size, (16, 16));
    assert_eq!(sheet.tags.len(), 1);
    assert_eq!(sheet.tags[0].name, "idle");
    // Frames are trimmed to their visible pixels: 8x6 and 10x4.
    assert_eq!(h.renderer.atlas.size(sheet.frames[0]), (8, 6));
    assert_eq!(h.renderer.atlas.size(sheet.frames[1]), (10, 4));

    let mut anim = sheet.tag("idle");
    assert_eq!(sheet.sprite(&anim), sheet.frames[0]);
    anim.tick(&sheet, 120.0);
    assert_eq!(sheet.sprite(&anim), sheet.frames[1]);
    anim.tick(&sheet, 150.0);
    assert_eq!(sheet.sprite(&anim), sheet.frames[0]);

    // Drawn at (20, 10) with a top-left pivot, the art (which starts at canvas 4,6) lands at 24,16.
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    f.sprite(sheet.frames[0], Vec2::new(20.0, 10.0));
    h.render();
    let img = h.renderer.read_final();
    assert_eq!(px(&img, 26, 16), [0x1e, 0x4a, 0x2a]); // outline, first row "..KKKK.."
    assert_eq!(px(&img, 26, 18), [0xff, 0xff, 0xff]); // eye, third row "KGWGGWGK"
    assert_eq!(px(&img, 24, 16), [0, 0, 0]); // transparent corner
}

/// Compares a full scene against a stored image. Set VOIDLITH_BLESS=1 to (re)write it.
/// The scene of the lit golden images: terrain with a crater, an orange light, a palette, a distortion ring.
/// `ramp_lighting` is the setting of the same name.
fn lit_scene(ramp_lighting: f32) -> (u32, u32, Vec<u8>) {
    let mut h = Headless::new(GfxConfig { virtual_size: (96, 54), guard: 16, ..small() }, 1).unwrap();
    let r = &mut h.renderer;
    // Two declared ramps: earth goes from night blue through brown to yellow, grass from night blue to green.
    let palette = Palette::from_hex(&[0x0b0d1a, 0x2d3350, 0x6d7a99, 0xcdd6e3, 0x5c3a22, 0xb0834a, 0x2f7336, 0xf07b23, 0xfdf07a])
        .with_ramps(&[&[0x0b0d1a, 0x2d3350, 0x5c3a22, 0xb0834a, 0xf07b23, 0xfdf07a], &[0x0b0d1a, 0x2d3350, 0x2f7336, 0xfdf07a]]);
    r.set_palette(Some(palette));
    r.settings.lighting = true;
    r.settings.ramp_lighting = ramp_lighting;
    r.settings.ambient = Color::linear(0.1, 0.1, 0.2);
    r.settings.sky_top = Color::hex(0x0b0d1a);
    r.settings.sky_bottom = Color::hex(0x2d3350);
    let t = h.world.create_terrain(96, 54, Vec2::ZERO, 10);
    t.generate(|x, y| {
        let surface = 30.0 + (x as f32 * 0.15).sin() * 6.0;
        (y as f32 >= surface).then_some(if (y as f32) < surface + 2.0 { [0x2f, 0x73, 0x36, 255] } else { [0x5c, 0x3a, 0x22, 255] })
    });
    t.carve_circle(Vec2::new(60.0, 34.0), 7.0, |_| {});
    let mut f = r.begin_frame();
    f.camera(Vec2::new(48.0, 27.0));
    f.light(Light::point(Vec2::new(30.0, 18.0), 50.0).color(Color::hex(0xf07b23)).intensity(1.5));
    f.sprite(Sprite::WHITE, Vec2::new(30.0, 18.0)).layer(20).unlit();
    f.distort_ring(Vec2::new(60.0, 34.0), 12.0, 4.0, 3.0);
    h.render();
    h.renderer.read_final()
}

#[test]
fn golden_lit_scene() {
    let (w, hgt, got) = lit_scene(0.0);
    assert_golden("tests/golden/lit_scene.png", w, hgt, &got);
}

#[test]
fn golden_lit_scene_with_ramp_lighting() {
    let (w, hgt, got) = lit_scene(1.0);
    // The same scene must come out differently, or the mode did nothing.
    assert_ne!(got, lit_scene(0.0).2);
    assert_golden("tests/golden/lit_scene_ramps.png", w, hgt, &got);
}

/// Compares an image with a reference PNG, or writes the reference when it is missing or `VOIDLITH_BLESS` is set.
fn assert_golden(path: &str, w: u32, hgt: u32, got: &[u8]) {
    if std::env::var("VOIDLITH_BLESS").is_ok() || !std::path::Path::new(path).exists() {
        save_png(path, w, hgt, got).unwrap();
        eprintln!("wrote {path}");
        return;
    }
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut want = vec![0u8; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut want).unwrap();
    assert_eq!(want.len(), got.len(), "golden image has a different size");
    // Tolerance from SPEC.md section 19.3: at most 2/255 per channel on at most 0.1% of pixels.
    let different = want.as_chunks::<4>().0.iter().zip(got.chunks_exact(4)).filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 2)).count();
    assert!(different * 1000 <= (w * hgt) as usize, "{different} pixels differ from {path}");
}

#[test]
fn golden_gi_cave() {
    // A cave with no lights at all: a seam of glowing ore and a pool of lava are the only sources.
    let mut h = Headless::new(GfxConfig { virtual_size: (96, 54), guard: 16, ..small() }, 1).unwrap();
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.015, 0.015, 0.03);
    r.settings.gi = Gi::radiance_cascades();
    let in_cave = |x: f32, y: f32| ((x - 48.0) / 40.0).powi(2) + ((y - 28.0) / 17.0 + (x * 0.2).sin() * 0.12).powi(2) < 1.0;
    let t = h.world.create_terrain(128, 86, Vec2::new(-16.0, -16.0), 10);
    t.generate(|x, y| {
        let (wx, wy) = (x as f32 - 16.0, y as f32 - 16.0);
        if in_cave(wx, wy) {
            // Lava along the floor, and a pillar of green moss rock standing in the cave.
            let pillar = (wx - 62.0).abs() < 3.0 && wy > 22.0;
            return if wy > 36.0 && wx < 44.0 {
                Some([0xf0, 0x7b, 0x23, 90])
            } else if pillar {
                Some([0x38, 0xb7, 0x64, 255])
            } else {
                None
            };
        }
        // Rock, with a seam of blue ore in the ceiling on the right.
        let ore = (wx - 74.0).abs() + (wy - 14.0).abs() * 2.0 < 10.0;
        Some(if ore { [0x41, 0xa6, 0xf6, 60] } else { [0x5c, 0x3a, 0x22, 255] })
    });
    let t = h.world.terrain.as_mut().unwrap();
    t.back_dim = 1.0;
    t.generate_back(|_, _| Some([0x6d, 0x7a, 0x99]));
    // Bounced light arrives one bounce per frame, so let it settle.
    for _ in 0..12 {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 27.0));
        h.render();
    }
    let (w, hgt, got) = h.renderer.read_final();
    if std::env::var("VOIDLITH_SHOTS").is_ok() {
        std::fs::create_dir_all("target/shots/03-gi").unwrap();
        save_png("target/shots/03-gi/golden_gi_cave.png", w, hgt, &got).unwrap();
        h.save_buffers("target/shots/03-gi", "golden_gi_cave_").unwrap();
    }
    assert_golden("tests/golden/gi_cave.png", w, hgt, &got);
}

#[test]
fn tiled_map_loads_layers_objects_collision_and_pixels() {
    let mut h = Headless::new(small(), 1).unwrap();
    let i = load_tiled(&mut h.renderer, &mut h.world, "assets/level.tmj", Vec2::ZERO, 10).unwrap();
    let map = &h.world.tilemaps[i];
    assert_eq!((map.size, map.tile), ((60, 24), (8, 8)));
    assert_eq!(map.layers.iter().map(|l| (l.name.as_str(), l.layer)).collect::<Vec<_>>(), [("background", 10), ("ground", 11), ("decor", 12)]);
    assert_eq!(map.objects.len(), 15, "13 creatures and torches, and the lift and the crusher");
    assert_eq!(map.objects_of_class("solid").count(), 2);
    assert_eq!(map.objects_of_class("slime").count(), 4);
    assert_eq!(map.objects_of_class("bat").count(), 3);
    let light = map.objects_of_class("torch").next().unwrap();
    assert_eq!(light.number("radius", 0.0), 70.0);
    assert_eq!(light.text("color"), Some("f9b83a"));

    // The border is brick and the crate is solid; the wall behind them and the torch are not.
    assert!(map.solid_at(0, 0) && map.solid_at(13, 12));
    assert!(!map.solid_at(5, 5) && !map.solid_at(4, 5));
    assert!(h.world.solid_point(Vec2::new(3.0, 3.0)));
    assert!(h.world.solid_box(Vec2::new(10.0, 100.0), Vec2::new(16.0, 105.0))); // dips into the grass at y=104
    assert!(!h.world.solid_box(Vec2::new(10.0, 90.0), Vec2::new(16.0, 104.0)));

    // The top-left tile is brick: its first pixel is the light stone, its last column the dark mortar.
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    h.render();
    let img = h.renderer.read_final();
    assert_eq!(px(&img, 0, 0), [0x6d, 0x7a, 0x99]);
    assert_eq!(px(&img, 7, 0), [0x49, 0x52, 0x73]);
    assert_eq!(px(&img, 12, 12), [0x1b, 0x1f, 0x33]); // background wall behind open space
}

#[test]
fn tiles_can_change_at_run_time() {
    let mut h = Headless::new(small(), 1).unwrap();
    let i = load_tiled(&mut h.renderer, &mut h.world, "assets/level.tmj", Vec2::ZERO, 10).unwrap();
    let map = &mut h.world.tilemaps[i];
    let brick = map.cell(1, 0, 0);
    assert!(!map.solid_at(3, 3));
    map.set_cell(1, 3, 3, brick);
    assert!(map.solid_at(3, 3));
    map.set_cell(1, 3, 3, 0);
    assert!(!map.solid_at(3, 3));
}

#[test]
fn gpu_pass_times_are_measured_only_when_asked() {
    let mut h = Headless::new(small(), 1).unwrap();
    let draw = |h: &mut Headless| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::ZERO);
        f.sprite(Sprite::WHITE, Vec2::ZERO);
        h.render();
    };

    // Off by default: nothing is measured and nothing is waiting to be read back.
    for _ in 0..3 {
        draw(&mut h);
    }
    h.renderer.flush_gpu_times();
    assert_eq!(h.renderer.gpu_times.frames(), 0);
    assert_eq!(h.renderer.gpu_times.total_ms(), 0.0);

    h.renderer.settings.gpu_timings = true;
    for _ in 0..6 {
        draw(&mut h);
    }
    h.renderer.flush_gpu_times();
    let t = &h.renderer.gpu_times;
    let names: Vec<&str> = t.passes().iter().map(|p| p.name).collect();
    assert_eq!(names.first(), Some(&"opaque"));
    assert_eq!(names.last(), Some(&"debug"));
    if !t.supported() {
        // An adapter without timestamp queries: the report stays empty and says why.
        assert_eq!(t.frames(), 0);
        assert!(t.to_string().contains("not supported"));
        return;
    }
    assert!(t.frames() >= 1, "no frame was measured");
    assert!(t.frames() <= 6);
    let ms = |name: &str| t.passes().iter().find(|p| p.name == name).unwrap().mean_ms;
    for name in ["opaque", "composite", "upscale"] {
        assert!(ms(name) > 0.0, "{name} was not timed");
        assert!(ms(name) < 1000.0, "{name} reports {} ms", ms(name));
    }
    // Lighting, bloom, distortion, palette quantization and the buffer inspector are off in this
    // scene, so their passes never ran, and nothing read the distance field.
    assert_eq!(ms("sdf"), 0.0);
    assert_eq!(ms("light"), 0.0);
    assert_eq!(ms("bloom"), 0.0);
    assert_eq!(ms("distort"), 0.0);
    assert_eq!(ms("quantize"), 0.0);
    assert_eq!(ms("inspect"), 0.0);
    assert_eq!(ms("debug"), 0.0);
    assert!((t.mean_total_ms() - t.passes().iter().map(|p| p.mean_ms).sum::<f32>()).abs() < 1e-6);

    h.renderer.gpu_times.reset();
    assert_eq!(h.renderer.gpu_times.frames(), 0);
    assert_eq!(h.renderer.gpu_times.mean_total_ms(), 0.0);
}

/// Two images agree to within one step per channel (sRGB rounding differs between drivers).
fn same_image(a: &(u32, u32, Vec<u8>), b: &(u32, u32, Vec<u8>)) -> bool {
    a.0 == b.0 && a.1 == b.1 && a.2.iter().zip(&b.2).all(|(x, y)| x.abs_diff(*y) <= 1)
}

fn near(got: [u8; 3], want: [u8; 3]) -> bool {
    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 1)
}

#[test]
fn buffer_inspector_shows_each_scene_buffer() {
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.05, 0.05, 0.05);
    // Red is not in this palette, so anything red on screen has not been through the quantizer.
    h.renderer.set_palette(Some(Palette::from_hex(&[0x000000, 0xffffff])));
    let draw = |h: &mut Headless| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0)); // view covers world (0,0)..(64,36)
        f.sprite(Sprite::WHITE, Vec2::new(10.0, 5.0)).layer(20).tint(Color::rgb8(255, 0, 0)).casts_shadow();
        f.sprite(Sprite::WHITE, Vec2::new(40.0, 20.0)).layer(7).unlit().emissive(1.0);
        f.light(Light::point(Vec2::new(12.0, 5.0), 30.0).shadow(Shadow::None));
        h.render();
    };
    draw(&mut h);
    let quantized = h.renderer.read_final();
    assert!(quantized.2.as_chunks::<4>().0.iter().all(|p| p[..3] == [0, 0, 0] || p[..3] == [255, 255, 255]));

    let r = &h.renderer;
    let (solid, glow, empty) = ((10, 5), (40, 20), (30, 30));
    let at = |view: BufferView, (x, y): (u32, u32)| px(&r.read_buffer(view), x, y);

    assert!(near(at(BufferView::Albedo, solid), [255, 0, 0]));
    assert!(near(at(BufferView::Albedo, glow), [255, 255, 255]));
    assert_eq!(at(BufferView::Albedo, empty), [0, 0, 0]);

    // Flat normals everywhere: nothing here has a normal map.
    assert!(near(at(BufferView::Normal, solid), [128, 128, 255]));
    assert!(near(at(BufferView::Normal, empty), [128, 128, 255]));

    // Red = emissive, green = occluder, blue = lit amount.
    assert!(near(at(BufferView::Material, solid), [0, 255, 255]));
    assert!(near(at(BufferView::Material, glow), [255, 0, 0]));
    assert_eq!(at(BufferView::Material, empty), [0, 0, 0]);

    // Grey, brighter for the higher layer, and black where nothing was drawn.
    let (front, back) = (at(BufferView::Depth, solid), at(BufferView::Depth, glow));
    assert!(front[0] == front[1] && front[1] == front[2]);
    assert!(front[0] > back[0] + 10 && back[0] > 20, "layer 20 {front:?}, layer 7 {back:?}");
    assert_eq!(at(BufferView::Depth, empty), [0, 0, 0]);

    // Orange inside the one occluder, blue everywhere else, brighter further away.
    let inside = at(BufferView::Sdf, solid);
    let (close, far) = (at(BufferView::Sdf, (13, 5)), at(BufferView::Sdf, (40, 30)));
    assert!(inside[0] > inside[2], "inside a solid should be orange, got {inside:?}");
    assert!(close[2] > close[0] && far[2] > far[0]);
    assert!(brightness(far) > brightness(close));

    // Light is worked out only for drawn, lit pixels; every other pixel holds the ambient colour.
    let ambient = at(BufferView::Light, empty);
    assert_eq!(at(BufferView::Light, glow), ambient);
    assert!(brightness(at(BufferView::Light, solid)) > brightness(ambient) + 100);

    // The lit image is what the quantizer receives: the red sprite, lit, is still red in it.
    let lit = at(BufferView::Lit, solid);
    assert!(lit[0] > 200 && lit[1] < 100 && lit[2] < 100, "got {lit:?}");

    // Reading buffers left the finished image alone.
    assert_eq!(r.read_final().2, quantized.2);
    assert!(same_image(&r.read_buffer(BufferView::Off), &quantized));

    // Switching the view on shows that buffer in place of the quantized image, unquantized...
    for view in BufferView::ALL {
        h.renderer.settings.buffer_view = view;
        draw(&mut h);
        assert!(same_image(&h.renderer.read_final(), &h.renderer.read_buffer(view)), "{view:?} on screen differs from read_buffer");
    }
    // ...and switching it off brings the game back unchanged.
    h.renderer.settings.buffer_view = BufferView::Off;
    draw(&mut h);
    assert_eq!(h.renderer.read_final().2, quantized.2);

    // With lighting off nothing reads the distance field, so the frame leaves it out and its view is black, not a stale field.
    h.renderer.settings.lighting = false;
    draw(&mut h);
    assert!(h.renderer.read_buffer(BufferView::Sdf).2.as_chunks::<4>().0.iter().all(|p| *p == [0, 0, 0, 255]));
    h.renderer.settings.lighting = true;
    draw(&mut h);
    assert_eq!(px(&h.renderer.read_buffer(BufferView::Sdf), solid.0, solid.1), inside);
}

#[test]
fn buffer_inspector_matches_read_buffer_with_gi_trails_and_distortion() {
    let mut h = Headless::new(small(), 1).unwrap();
    let push = push_map(&mut h, 8, 8, 255, 128);
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.02, 0.02, 0.02);
    h.renderer.settings.gi = Gi::radiance_cascades();
    h.renderer.settings.trail_ticks = 12.0;

    let mut step = 0u32;
    let mut draw = |h: &mut Headless, distort: bool| {
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(Sprite::WHITE, Vec2::new(16.0, 18.0)).tint(Color::rgb8(255, 160, 40)).unlit().emissive(1.0);
        f.sprite(Sprite::WHITE, Vec2::new(24.0 + step as f32, 12.0)).tint(Color::rgb8(80, 220, 255)).trail(1.0);
        if distort {
            f.distort(push, Vec2::new(28.0, 14.0), Distort::map(3.0));
        }
        drop(f);
        h.render();
        step += 1;
    };

    // Warm up trails so ping-pong history is populated, then check on-screen vs read_buffer parity.
    draw(&mut h, true);
    for view in [BufferView::Gi, BufferView::History, BufferView::Distortion, BufferView::Sdf] {
        h.renderer.settings.buffer_view = view;
        draw(&mut h, true);
        let live = h.renderer.read_final();
        let read = h.renderer.read_buffer(view);
        assert!(same_image(&live, &read), "{view:?} live inspector differs from read_buffer");
    }

    // Turn optional passes off and verify both live inspect and read_buffer agree on inactive buffers.
    h.renderer.settings.gi = Gi::Off;
    h.renderer.settings.trail_ticks = 0.0;
    for (view, expected) in [
        (BufferView::Gi, [0, 0, 0]),
        (BufferView::History, [0, 0, 0]),
        (BufferView::Distortion, [128, 128, 128]),
    ] {
        h.renderer.settings.buffer_view = view;
        draw(&mut h, false);
        let live = h.renderer.read_final();
        let read = h.renderer.read_buffer(view);
        assert!(same_image(&live, &read), "inactive {view:?} live inspector differs from read_buffer");
        assert!(near(px(&live, 32, 18), expected), "inactive {view:?} expected {expected:?}, got {:?}", px(&live, 32, 18));
    }
}

#[test]
fn buffer_view_cycles_through_every_buffer_and_back_to_off() {
    let mut seen = Vec::new();
    let mut v = BufferView::Off;
    loop {
        v = v.next();
        if v == BufferView::Off {
            break;
        }
        seen.push(v);
        assert!(seen.len() <= BufferView::ALL.len(), "the cycle never returns to Off");
    }
    assert_eq!(seen, BufferView::ALL);
    let names: Vec<&str> = seen.iter().map(|v| v.name()).collect();
    assert_eq!(names, ["albedo", "normal", "material", "depth", "sdf", "light", "lit", "gi", "history", "distortion", "fluid", "volumetrics", "gloss", "frame_history", "fog"]);
}

#[test]
fn headless_saves_every_buffer_as_a_png() {
    let mut h = Headless::new(small(), 1).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    f.sprite(Sprite::WHITE, Vec2::new(10.0, 5.0));
    h.render();
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("buffers");
    std::fs::create_dir_all(&dir).unwrap();
    h.save_buffers(&dir, "t_").unwrap();
    for view in BufferView::ALL {
        let path = dir.join(format!("t_{}.png", view.name()));
        let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
        let info = decoder.read_info().unwrap();
        assert_eq!((info.info().width, info.info().height), (64, 36), "{}", path.display());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A flat sprite of one colour, for backdrops and walls.
fn block(h: &mut Headless, w: u32, hgt: u32, rgb: [u8; 3]) -> Sprite {
    let px: Vec<u8> = (0..w * hgt).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    h.renderer.sprite_from_rgba(w, hgt, &px, (0, 0))
}

/// A renderer with lighting and global illumination on, no ambient light, and a grey backdrop to catch the light.
fn gi_stage() -> (Headless, Sprite) {
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::BLACK;
    h.renderer.settings.gi = Gi::radiance_cascades();
    let back = block(&mut h, 80, 52, [200, 200, 200]);
    (h, back)
}

#[test]
fn glowing_pixels_light_the_scene_and_a_thin_wall_stops_the_light() {
    let (mut h, back) = gi_stage();
    let lamp = block(&mut h, 4, 4, [255, 160, 60]);
    // Two pixels thick, and taller than the view plus its guard band so that nothing gets round it.
    let upright = block(&mut h, 2, 52, [90, 90, 90]);
    let flat = block(&mut h, 80, 2, [90, 90, 90]);
    let draw = |h: &mut Headless, lamp_at: Vec2, wall: Option<(Sprite, Vec2)>| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0)); // view covers world (0,0)..(64,36)
        f.sprite(back, Vec2::new(-8.0, -8.0)).layer(1);
        f.sprite(lamp, lamp_at).layer(5).unlit().emissive(1.0);
        if let Some((sprite, at)) = wall {
            f.sprite(sprite, at).layer(5).casts_shadow();
        }
        h.render();
        h.renderer.read_buffer(BufferView::Gi)
    };

    // No wall: the lamp lights the backdrop on both sides, more strongly nearby.
    let open = draw(&mut h, Vec2::new(10.0, 16.0), None);
    assert!(brightness(px(&open, 20, 18)) > 200, "near the lamp: {:?}", px(&open, 20, 18));
    assert!(brightness(px(&open, 50, 18)) > 60, "far from the lamp: {:?}", px(&open, 50, 18));
    assert!(brightness(px(&open, 20, 18)) > brightness(px(&open, 50, 18)));
    // The light is the lamp's colour: more red than blue.
    assert!(px(&open, 20, 18)[0] > px(&open, 20, 18)[2] + 40);

    // An upright wall at every alignment with the probe grid, with the lamp far from it and right next to it.
    for wall_x in 28..32 {
        for lamp_x in [10.0, wall_x as f32 - 6.0] {
            // Several frames, so that bounced light has had time to get anywhere it can.
            let mut img = draw(&mut h, Vec2::new(lamp_x, 16.0), Some((upright, Vec2::new(wall_x as f32, -8.0))));
            for _ in 0..5 {
                img = draw(&mut h, Vec2::new(lamp_x, 16.0), Some((upright, Vec2::new(wall_x as f32, -8.0))));
            }
            assert!(brightness(px(&img, wall_x as u32 - 2, 18)) > 100, "the lit side is dark with the wall at {wall_x}");
            for y in 0..36 {
                for x in wall_x as u32 + 2..64 {
                    assert_eq!(px(&img, x, y), [0, 0, 0], "light leaked to ({x}, {y}) with the wall at x={wall_x}, lamp at x={lamp_x}");
                }
            }
        }
    }

    // The same for a wall lying flat under the lamp.
    for wall_y in 22..26 {
        let mut img = draw(&mut h, Vec2::new(30.0, 12.0), Some((flat, Vec2::new(-8.0, wall_y as f32))));
        for _ in 0..5 {
            img = draw(&mut h, Vec2::new(30.0, 12.0), Some((flat, Vec2::new(-8.0, wall_y as f32))));
        }
        assert!(brightness(px(&img, 30, wall_y as u32 - 2)) > 100);
        for y in wall_y as u32 + 2..36 {
            for x in 0..64 {
                assert_eq!(px(&img, x, y), [0, 0, 0], "light leaked to ({x}, {y}) with the wall at y={wall_y}");
            }
        }
    }
}

#[test]
fn light_bounces_off_a_surface_and_takes_its_colour() {
    let (mut h, back) = gi_stage();
    let lamp = block(&mut h, 8, 8, [255, 255, 255]);
    let red_wall = block(&mut h, 2, 52, [220, 30, 30]);
    let settle = |h: &mut Headless, bounce: f32| {
        h.renderer.settings.gi = Gi::RadianceCascades { cascades: 5, interval: 1.0, strength: 3.0, bounce };
        let mut img = (0, 0, Vec::new());
        // Several frames: each one adds one more bounce.
        for _ in 0..8 {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(32.0, 18.0));
            f.sprite(back, Vec2::new(-8.0, -8.0)).layer(1);
            f.sprite(lamp, Vec2::new(20.0, 14.0)).layer(5).unlit().emissive(1.0);
            f.sprite(red_wall, Vec2::new(50.0, -8.0)).layer(5).casts_shadow();
            h.render();
            img = h.renderer.read_buffer(BufferView::Gi);
        }
        img
    };
    let near_wall = (46, 18);

    // With no bounce the white lamp gives white light everywhere.
    let direct = px(&settle(&mut h, 0.0), near_wall.0, near_wall.1);
    assert!(direct[0] > 60 && direct[0].abs_diff(direct[1]) <= 1 && direct[0].abs_diff(direct[2]) <= 1, "{direct:?}");

    // With it, the wall sends red light back: more red next to the wall, the other channels unchanged.
    let bounced = px(&settle(&mut h, 1.0), near_wall.0, near_wall.1);
    assert!(bounced[0] > direct[0] + 15, "no red came back from the wall: {bounced:?} against {direct:?}");
    assert!(bounced[1].abs_diff(direct[1]) <= 6 && bounced[2].abs_diff(direct[2]) <= 6, "{bounced:?} against {direct:?}");
}

#[test]
fn global_illumination_runs_only_when_it_and_lighting_are_on() {
    let (mut h, back) = gi_stage();
    h.renderer.settings.gpu_timings = true;
    let lamp = block(&mut h, 4, 4, [255, 160, 60]);
    let draw = |h: &mut Headless| {
        for _ in 0..4 {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(32.0, 18.0));
            f.sprite(back, Vec2::new(-8.0, -8.0)).layer(1);
            f.sprite(lamp, Vec2::new(10.0, 16.0)).layer(5).unlit().emissive(1.0);
            h.render();
        }
        h.renderer.flush_gpu_times();
        let ms = h.renderer.gpu_times.passes().iter().find(|p| p.name == "gi").unwrap().mean_ms;
        let timed = h.renderer.gpu_times.supported();
        h.renderer.gpu_times.reset();
        (h.renderer.read_final(), h.renderer.read_buffer(BufferView::Gi), ms, timed)
    };
    let dark = |img: &(u32, u32, Vec<u8>)| img.2.as_chunks::<4>().0.iter().all(|p| p[..3] == [0, 0, 0]);

    let (lit, gi, ms, timed) = draw(&mut h);
    assert!(brightness(px(&lit, 20, 18)) > 100, "the lamp should light the backdrop");
    assert!(!dark(&gi));
    assert!(!timed || ms > 0.0, "the gi passes were not timed");

    // Off: the backdrop is black again, the view of it is black, and no pass ran.
    h.renderer.settings.gi = Gi::Off;
    let (lit, gi, ms, _) = draw(&mut h);
    assert_eq!(px(&lit, 20, 18), [0, 0, 0]);
    assert!(dark(&gi));
    assert_eq!(ms, 0.0);

    // On, but with lighting off: nothing to add light to, so it does not run either.
    h.renderer.settings.gi = Gi::radiance_cascades();
    h.renderer.settings.lighting = false;
    let (_, gi, ms, _) = draw(&mut h);
    assert!(dark(&gi));
    assert_eq!(ms, 0.0);
}


#[test]
fn bounced_light_stays_put_while_the_camera_scrolls() {
    let (mut h, back) = gi_stage();
    let lamp = block(&mut h, 4, 4, [255, 160, 60]);
    let wall = block(&mut h, 2, 20, [60, 200, 90]);
    // The light at one world pixel, seen through a camera that has moved `dx` pixels.
    let spot = Vec2::new(26.0, 20.0);
    let mut seen = Vec::new();
    for dx in 0..12 {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0 + dx as f32, 18.0 + (dx / 3) as f32));
        f.sprite(back, Vec2::new(-20.0, -20.0)).layer(1);
        f.sprite(lamp, Vec2::new(14.0, 16.0)).layer(5).unlit().emissive(1.0);
        f.sprite(wall, Vec2::new(36.0, 8.0)).layer(5).casts_shadow();
        h.render();
        let img = h.renderer.read_buffer(BufferView::Gi);
        seen.push(px(&img, (spot.x - dx as f32) as u32, (spot.y - (dx / 3) as f32) as u32));
    }
    // The first frames are still gathering bounces. After that the value must hold still.
    let settled = &seen[4..];
    for c in settled {
        assert!(c.iter().zip(settled[0]).all(|(a, b)| a.abs_diff(b) <= 3), "the light at a fixed world pixel changed while scrolling: {seen:?}");
    }
}

#[test]
fn tiles_use_their_sprites_data_and_glowing_tiles_light_the_scene() {
    use voidlith::world::tilemap::{FLIP_H, LayerDesc, encode_cell};
    let (mut h, back) = gi_stage();
    let tile_px: Vec<u8> = [90, 90, 90, 255].repeat(64);
    // The map exists before any sprite has data, so its layers must pick the data up later.
    let plain = h.renderer.add_sprite(8, 8, &tile_px, None, (0, 0)).unwrap();
    let mut cells = vec![0u32; 8 * 4];
    cells[0] = encode_cell(Some(plain), 0, false);
    let map = h.world.add_tilemap(Vec2::ZERO, (8, 4), (8, 8), vec![LayerDesc { name: "tiles".into(), layer: 5, cells, ..Default::default() }], Vec::new());
    let draw = |h: &mut Headless| {
        for _ in 0..3 {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(32.0, 18.0)); // view covers world (0,0)..(64,36); a tile is 8 px
            f.sprite(back, Vec2::new(-8.0, -8.0)).layer(1);
            h.render();
        }
    };
    draw(&mut h);
    let at = |h: &Headless, view: BufferView, x: u32, y: u32| px(&h.renderer.read_buffer(view), x, y);
    assert_eq!(at(&h, BufferView::Material, 3, 3), [0, 0, 255]);
    assert_eq!(at(&h, BufferView::Gi, 30, 12), [0, 0, 0], "nothing glows yet");

    // Data per pixel: rg = normal, b = glow, a = occluder.
    let data = |normal_x: u8, glow: u8, occluder: u8| [normal_x, 128, glow, occluder].repeat(64);
    let lamp = h.renderer.add_sprite(8, 8, &tile_px, Some(&data(128, 255, 0)), (0, 0)).unwrap();
    let block = h.renderer.add_sprite(8, 8, &tile_px, Some(&data(128, 0, 255)), (0, 0)).unwrap();
    let slope = h.renderer.add_sprite(8, 8, &tile_px, Some(&data(228, 0, 0)), (0, 0)).unwrap();
    let m = &mut h.world.tilemaps[map];
    m.set_cell(0, 2, 1, encode_cell(Some(lamp), 0, false));
    m.set_cell(0, 5, 0, encode_cell(Some(block), 0, false));
    m.set_cell(0, 5, 1, encode_cell(Some(block), 0, false));
    m.set_cell(0, 5, 2, encode_cell(Some(block), 0, false));
    m.set_cell(0, 0, 3, encode_cell(Some(slope), 0, false));
    m.set_cell(0, 1, 3, encode_cell(Some(slope), FLIP_H, false));
    draw(&mut h);

    // The lamp tile glows, the block tiles are occluders without being solid, the first tile is unchanged.
    assert_eq!(at(&h, BufferView::Material, 20, 12), [255, 0, 255]);
    assert_eq!(at(&h, BufferView::Material, 44, 12), [0, 255, 255]);
    assert_eq!(at(&h, BufferView::Material, 3, 3), [0, 0, 255]);
    assert!(!h.world.tilemaps[map].solid_at(5, 1), "data makes a tile block light, not movement");
    // A painted normal leans right; mirrored with the tile it leans left.
    assert!(near(at(&h, BufferView::Normal, 4, 28), [228, 128, 206]), "{:?}", at(&h, BufferView::Normal, 4, 28));
    assert!(near(at(&h, BufferView::Normal, 12, 28), [28, 128, 206]), "{:?}", at(&h, BufferView::Normal, 12, 28));

    // With no light anywhere, the lamp tile lights the backdrop, and the column of block tiles stops it.
    assert!(brightness(at(&h, BufferView::Gi, 30, 12)) > 150, "{:?}", at(&h, BufferView::Gi, 30, 12));
    assert_eq!(at(&h, BufferView::Gi, 52, 12), [0, 0, 0], "light got past the occluder tiles");
}

#[test]
fn ramp_lighting_moves_a_colour_down_its_own_ramp() {
    // A red on a painter's ramp whose shadow is purple, and a second ramp holding the colour that
    // plain darkening of that red arrives at.
    let (shadow, red, highlight) = (0x4a2a6a, 0xc0403a, 0xf0a060);
    let dim = |lightness: f32| {
        // The grey light that brings the red down to a given OKLab lightness: lightness goes with the cube root.
        let k = (lightness / Color::hex(red).oklab()[0]).powi(3);
        Color::linear(k, k, k)
    };
    let light = dim(Color::hex(shadow).oklab()[0]);
    let [r, g, b] = Color::hex(red).scale(light.r).to_rgb8();
    let dark_red = (r as u32) << 16 | (g as u32) << 8 | b as u32;
    let palette = Palette::from_hex(&[shadow, red, highlight, dark_red, 0xd0b090, 0x000000])
        .with_ramps(&[&[shadow, red, highlight], &[dark_red, 0xd0b090]]);
    let bytes = |hex: u32| [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8];

    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.set_palette(Some(palette));
    h.renderer.settings.lighting = true;
    h.renderer.settings.dither = 0.0;
    let mut shot = |ambient: Color, ramp_lighting: f32| {
        h.renderer.settings.ambient = ambient;
        h.renderer.settings.ramp_lighting = ramp_lighting;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(Sprite::WHITE, Vec2::new(10.0, 5.0)).tint(Color::hex(red));
        f.sprite(Sprite::WHITE, Vec2::new(20.0, 5.0)).tint(Color::hex(red)).unlit();
        h.render();
        let img = h.renderer.read_final();
        (px(&img, 10, 5), px(&img, 20, 5))
    };

    // Plain lighting: the darkened red snaps to the nearest colour, which belongs to the other ramp.
    assert_eq!(shot(light, 0.0).0, bytes(dark_red));
    // Ramp-aware: it lands on the next colour down its own ramp, the purple shadow.
    assert_eq!(shot(light, 1.0).0, bytes(shadow));
    // In full light the colour is itself in both modes, and so is a sprite that ignores lighting.
    assert_eq!(shot(Color::WHITE, 1.0), (bytes(red), bytes(red)));
    assert_eq!(shot(light, 1.0).1, bytes(red));
    // Brighter than full light, it climbs to the highlight.
    let bright = dim(Color::hex(highlight).oklab()[0]);
    assert_eq!(shot(bright, 1.0).0, bytes(highlight));
}

#[test]
fn ramps_are_declared_or_guessed_from_the_palette() {
    // Guessed: every colour is linked to the nearest darker colour of similar hue and saturation,
    // greys to greys, and a ramp is a chain of links.
    let p = Palette::from_hex(&[0xf0a060, 0x202020, 0x802010, 0x3050c0, 0xe0e0e0, 0xc04020, 0x102060, 0x80a0f0, 0x808080]);
    let hex = |i: &u8| {
        let [r, g, b] = p.colors[*i as usize].to_rgb8();
        (r as u32) << 16 | (g as u32) << 8 | b as u32
    };
    let mut ramps: Vec<Vec<u32>> = p.ramps().iter().map(|r| r.iter().map(hex).collect()).collect();
    ramps.sort();
    assert_eq!(ramps, [vec![0x102060, 0x3050c0, 0x80a0f0], vec![0x202020, 0x808080, 0xe0e0e0], vec![0x802010, 0xc04020, 0xf0a060]]);

    // Declared in code: kept as given, ordered dark to light, and a colour may be shared.
    let p = Palette::from_hex(&[0x101020, 0x802010, 0xf0a060, 0x3050c0]).with_ramps(&[&[0xf0a060, 0x101020, 0x802010], &[0x101020, 0x3050c0]]);
    assert_eq!(p.ramps(), [vec![0, 1, 2], vec![0, 3]]);

    // Declared in a palette file: `ramp` lines, whose colours join the palette.
    let p = Palette::from_hex_file("101020\n#3050c0\nramp 101020 802010 f0a060\n").unwrap();
    assert_eq!(p.colors.len(), 4);
    assert_eq!(p.ramps(), [vec![0, 2, 3]]);
    assert!(Palette::from_hex_file("101020\nramp 101020 nothex\n").is_err());
}


#[test]
fn a_sprite_drawn_with_trail_leaves_a_fading_trail_fixed_to_the_world() {
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.trail_ticks = 10.0;
    let red = [255, 0, 0];
    // One tick and one frame. `camera` is the top-left corner of the view; the sprite is at `at`, or absent.
    let frame = |h: &mut Headless, camera: Vec2, at: Option<Vec2>, wall: bool| {
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(camera + Vec2::new(32.0, 18.0));
        if let Some(at) = at {
            f.sprite(Sprite::WHITE, at).layer(10).tint(Color::rgb8(255, 0, 0)).trail(1.0);
        }
        if wall {
            // In front of the sprite's layer, over the first pixel it visited.
            f.sprite(Sprite::WHITE, Vec2::new(8.0, 4.0)).layer(20).tint(Color::rgb8(0, 0, 255));
        }
        h.render();
        h.renderer.read_final()
    };
    // World pixels (8, 4) and (9, 4) differ in how soon the dither drops them: (8, 4) is shown
    // while any strength above 1/32 is left, (9, 4) only above 17/32.
    let (first, second) = (Vec2::new(8.0, 4.0), Vec2::new(9.0, 4.0));
    let still = Vec2::ZERO;
    frame(&mut h, still, Some(first), false);
    frame(&mut h, still, Some(second), false);
    // The sprite jumps away: both pixels it visited still show it.
    let img = frame(&mut h, still, Some(Vec2::new(40.0, 20.0)), false);
    assert_eq!(px(&img, 8, 4), red);
    assert_eq!(px(&img, 9, 4), red);
    assert_eq!(px(&img, 40, 20), red);
    assert_eq!(px(&img, 10, 4), [0, 0, 0], "the trail is only where the sprite was");

    // The camera scrolls three pixels right and one down per tick: the trail stays on its world pixels.
    let mut camera = still;
    for _ in 0..2 {
        camera += Vec2::new(3.0, 1.0);
        let img = frame(&mut h, camera, None, false);
        assert_eq!(px(&img, 8 - camera.x as u32, 4 - camera.y as u32), red, "the trail moved with the camera");
    }
    // After four more ticks the second pixel has 0.5 left, below its dither threshold, and the first 0.4, above its own.
    for _ in 0..2 {
        frame(&mut h, camera, None, false);
    }
    let img = frame(&mut h, camera, None, false);
    assert_eq!(px(&img, 9 - camera.x as u32, 4 - camera.y as u32), [0, 0, 0], "a fading trail thins out");
    assert_eq!(px(&img, 8 - camera.x as u32, 4 - camera.y as u32), red);
    // Something in front of the trail hides it; the history view still holds it.
    let img = frame(&mut h, camera, None, true);
    assert_eq!(px(&img, 8 - camera.x as u32, 4 - camera.y as u32), [0, 0, 255]);
    let history = h.renderer.read_buffer(BufferView::History);
    assert!(px(&history, 8 - camera.x as u32, 4 - camera.y as u32)[0] > 0);
    // Ten ticks after it was left, nothing remains.
    for _ in 0..4 {
        frame(&mut h, camera, None, false);
    }
    let img = frame(&mut h, camera, None, false);
    assert!(img.2.as_chunks::<4>().0.iter().all(|p| p[..3] == [0, 0, 0]), "the trail never faded out");

    // Off: the same sprite leaves nothing behind, and the pass does not run.
    h.renderer.settings.trail_ticks = 0.0;
    frame(&mut h, still, Some(first), false);
    let img = frame(&mut h, still, Some(Vec2::new(40.0, 20.0)), false);
    assert_eq!(px(&img, 8, 4), [0, 0, 0]);
    assert!(h.renderer.read_buffer(BufferView::History).2.as_chunks::<4>().0.iter().all(|p| p[..3] == [0, 0, 0]));
}

#[test]
fn golden_trail() {
    // A lit ball swings along an arc over a backdrop for twelve ticks and leaves its trail.
    let mut h = Headless::new(GfxConfig { virtual_size: (96, 54), guard: 16, ..small() }, 1).unwrap();
    h.renderer.settings = Settings::pixel_art();
    h.renderer.set_palette(Some(Palette::from_hex(&[0x0b0d1a, 0x2d3350, 0x6d7a99, 0xcdd6e3, 0xd1401f, 0xf07b23, 0xfdf07a])));
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.5, 0.5, 0.6);
    h.renderer.settings.trail_ticks = 14.0;
    let back = block(&mut h, 128, 86, [0x2d, 0x33, 0x50]);
    let ball = h.renderer.sprite_from_rows(&[".ooo.", "oyyyo", "oyyyo", "oyyyo", ".ooo."], &[('o', 0xf07b23), ('y', 0xfdf07a)], (2, 2));
    for tick in 0..12 {
        h.renderer.sim_steps = 1;
        let a = tick as f32 * 0.22;
        let mut f = h.renderer.begin_frame();
        // The camera drifts too, so the golden image also holds the trail's world alignment.
        f.camera(Vec2::new(48.0 + tick as f32, 27.0));
        f.sprite(back, Vec2::new(-16.0, -16.0)).layer(1);
        f.sprite(ball, Vec2::new(20.0 + a.sin() * 60.0, 42.0 - a.sin() * 30.0 * a.cos())).layer(10).trail(0.9);
        f.light(Light::point(Vec2::new(60.0, 10.0), 90.0).shadow(Shadow::None));
        h.render();
    }
    let (w, hgt, got) = h.renderer.read_final();
    if std::env::var("VOIDLITH_SHOTS").is_ok() {
        std::fs::create_dir_all("target/shots/05-trails").unwrap();
        save_png("target/shots/05-trails/golden_trail.png", w, hgt, &got).unwrap();
        h.save_buffers("target/shots/05-trails", "golden_trail_").unwrap();
    }
    assert_golden("tests/golden/trail.png", w, hgt, &got);
}

/// How the light of the held-dither test moves.
#[derive(Copy, Clone, PartialEq)]
enum Motion {
    Still,
    /// Back and forth over a pixel and a half, never faster than a fifth of a pixel per frame.
    Sway,
    /// Steadily one way, a quarter of a pixel per frame.
    Drift,
}

#[test]
fn a_held_dither_shimmers_far_less_under_a_slowly_moving_light() {
    // A lit backdrop whose brightness falls away from one light. Wherever the light moves, the
    // dithered boundaries between palette colours move with it. Returns how many pixels changed
    // colour from one frame to the next, summed over 60 frames, and the first and last pictures.
    let run = |hold: f32, motion: Motion, camera_moves: bool| {
        let mut h = Headless::new(small(), 1).unwrap();
        h.renderer.set_palette(Some(Palette::from_hex(&[0x0b0d1a, 0x2d3350, 0x6d7a99, 0xcdd6e3])));
        h.renderer.settings.lighting = true;
        h.renderer.settings.ambient = Color::linear(0.02, 0.02, 0.03);
        h.renderer.settings.dither_hold = hold;
        let back = block(&mut h, 160, 60, [0xcd, 0xd6, 0xe3]);
        let (mut changed, mut last): (usize, Option<Vec<[u8; 3]>>) = (0, None);
        let mut first = Vec::new();
        for frame in 0..60 {
            let moved = match motion {
                Motion::Still => 0.0,
                Motion::Sway => (frame as f32 * 0.25).sin() * 0.75,
                Motion::Drift => frame as f32 * 0.25,
            };
            // The camera may scroll a pixel every fourth frame. The picture is then compared on world pixels.
            let scroll = if camera_moves { (frame / 4) as u32 } else { 0 };
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(32.0 + scroll as f32, 18.0));
            f.sprite(back, Vec2::new(-8.0, -8.0)).layer(1);
            f.light(Light::point(Vec2::new(20.0 + moved, 16.0), 40.0).shadow(Shadow::None));
            h.render();
            let img = h.renderer.read_final();
            // Keep the 48 world columns that stay in view throughout.
            let world: Vec<[u8; 3]> = (0..img.1).flat_map(|y| (16 - scroll..64 - scroll).map(move |x| (x, y))).map(|(x, y)| px(&img, x, y)).collect();
            match &last {
                Some(last) => changed += last.iter().zip(&world).filter(|(a, b)| a != b).count(),
                None => first = world.clone(),
            }
            last = Some(world);
        }
        (changed, first, last.unwrap())
    };
    const HOLD: f32 = 0.03;

    // A still scene: nothing changes from frame to frame either way, and the picture is the same with and without.
    let (plain_changes, plain_first, plain_last) = run(0.0, Motion::Still, false);
    let (held_changes, held_first, held_last) = run(HOLD, Motion::Still, false);
    assert_eq!((plain_changes, held_changes), (0, 0));
    assert_eq!(plain_first, held_first);
    assert_eq!(plain_last, held_last);
    // The first frame has no memory yet, so it is the plain picture whatever moves later.
    assert_eq!(run(HOLD, Motion::Drift, false).1, run(0.0, Motion::Drift, false).1);

    // A light that sways: the plain dither flips the same pixels to and fro; the held one mostly sits still.
    let (plain, _, _) = run(0.0, Motion::Sway, false);
    let (held, _, _) = run(HOLD, Motion::Sway, false);
    eprintln!("sway: {plain} pixels changed colour over 60 frames plain, {held} held");
    assert!(plain > 300, "the plain dither should shimmer in this scene, changed {plain}");
    assert!(held * 4 < plain, "sway: held {held}, plain {plain}");

    // A light that drifts steadily one way: every pixel has to follow in the end, so the hold can
    // only delay changes, not remove them. It must not add any, and the picture must keep up.
    let (plain, _, plain_last) = run(0.0, Motion::Drift, false);
    let (held, _, held_last) = run(HOLD, Motion::Drift, false);
    eprintln!("drift: {plain} plain, {held} held");
    assert!(held > 0 && held <= plain, "drift: held {held}, plain {plain}");
    let behind = plain_last.iter().zip(&held_last).filter(|(a, b)| a != b).count();
    eprintln!("drift: {behind} of {} pixels differ from the plain picture at the end", plain_last.len());
    assert!(behind * 5 < plain_last.len(), "the held picture fell behind the light: {behind} pixels differ");

    // The memory is kept on world pixels: scrolling the camera under a still light changes nothing.
    assert_eq!(run(HOLD, Motion::Still, true).0, 0);
    // And it still helps while the camera scrolls under a swaying light.
    let (plain, _, _) = run(0.0, Motion::Sway, true);
    let (held, _, _) = run(HOLD, Motion::Sway, true);
    assert!(held * 4 < plain, "while scrolling: held {held}, plain {plain}");
}

/// A sprite of one colour whose red and green say which way a distortion map pushes.
fn push_map(h: &mut Headless, w: u32, hgt: u32, red: u8, green: u8) -> Sprite {
    block(h, w, hgt, [red, green, 0])
}

#[test]
fn distortion_sprites_and_rings_push_the_picture_by_whole_pixels() {
    let mut h = Headless::new(small(), 1).unwrap();
    let column = block(&mut h, 1, 52, [255, 255, 255]);
    let right = push_map(&mut h, 8, 8, 255, 128);
    let down = push_map(&mut h, 8, 8, 128, 255);
    // The scene: one white column at x = 22 on black. `bend` records what should distort it.
    let shot = |h: &mut Headless, bend: &dyn Fn(&mut Frame)| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0)); // view covers world (0,0)..(64,36)
        f.sprite(column, Vec2::new(22.0, -8.0));
        bend(&mut f);
        h.render();
        h.renderer.read_final()
    };
    // Where the white column shows up on a row.
    let white_at = |img: &(u32, u32, Vec<u8>), y: u32| -> Vec<u32> { (0..64).filter(|&x| px(img, x, y) == [255, 255, 255]).collect() };

    let plain = shot(&mut h, &|_| {});
    assert_eq!(white_at(&plain, 12), [22]);
    assert_eq!(px(&h.renderer.read_buffer(BufferView::Distortion), 22, 12), [128, 128, 128], "nothing is pushed");

    // A map that pushes right by three pixels, covering x 20..28 and y 10..18.
    let at = Vec2::new(20.0, 10.0);
    let img = shot(&mut h, &|f| {
        f.distort(right, at, Distort::map(3.0));
    });
    assert_eq!(white_at(&img, 12), [25], "inside the sprite the column moves three pixels right");
    assert_eq!(white_at(&img, 9), [22], "above the sprite it stays");
    assert_eq!(white_at(&img, 18), [22], "below the sprite it stays");
    // The inspector shows the push: red above mid grey is to the right.
    let view = px(&h.renderer.read_buffer(BufferView::Distortion), 24, 12);
    assert!(view[0] > 170 && view[1].abs_diff(128) <= 1, "{view:?}");

    // Mirrored, the same map pushes left; a green map pushes down.
    let img = shot(&mut h, &|f| {
        f.distort(right, at, Distort::map(3.0)).flip_x(true);
    });
    assert_eq!(white_at(&img, 12), [19, 22], "pushed left: the column also shows through from outside the sprite");
    let img = shot(&mut h, &|f| {
        f.distort(down, at, Distort::map(3.0));
    });
    assert_eq!(white_at(&img, 12), [22], "a downward push leaves a vertical column where it is");

    // Pushes add up, and the sum is rounded to whole pixels: 1.4 + 1.4 = 2.8 moves three, 1.4 alone moves one.
    let img = shot(&mut h, &|f| {
        f.distort(right, at, Distort::map(1.4));
        f.distort(right, at, Distort::map(1.4));
    });
    assert_eq!(white_at(&img, 12), [25]);
    let img = shot(&mut h, &|f| {
        f.distort(right, at, Distort::map(1.4));
    });
    assert_eq!(white_at(&img, 12), [23]);

    // A ring and a sprite in the same frame both act. The ring is centred left of the column and
    // pushes outwards, here to the right, on rows the sprite does not cover.
    let img = shot(&mut h, &|f| {
        f.distort(right, at, Distort::map(3.0));
        f.distort_ring(Vec2::new(10.0, 28.0), 12.0, 6.0, 4.0);
    });
    assert_eq!(white_at(&img, 12), [25], "the sprite still pushes");
    assert!(white_at(&img, 28).iter().all(|&x| x > 22) && !white_at(&img, 28).is_empty(), "the ring pushes too: {:?}", white_at(&img, 28));

    // More distortion sprites than the buffer holds are counted and dropped, as with every other buffer.
    let mut tight = Headless::new(GfxConfig { max_distort_sprites: 2, ..small() }, 1).unwrap();
    let map = push_map(&mut tight, 4, 4, 255, 128);
    let mut f = tight.renderer.begin_frame();
    for _ in 0..5 {
        f.distort(map, Vec2::ZERO, Distort::map(1.0));
    }
    tight.render();
    assert_eq!(tight.renderer.dropped(), 3);
}

#[test]
fn golden_distortion() {
    // Heat haze over one part of a striped wall and a shockwave over another, overlapping in the middle.
    let mut h = Headless::new(GfxConfig { virtual_size: (96, 54), guard: 16, ..small() }, 1).unwrap();
    h.renderer.set_palette(Some(Palette::from_hex(&[0x0b0d1a, 0x2d3350, 0x6d7a99, 0xcdd6e3, 0xd1401f, 0xf07b23])));
    let stripes: Vec<u8> = (0..128 * 86).flat_map(|i| if (i % 128) / 4 % 2 == 0 { [0x2d, 0x33, 0x50, 255] } else { [0x6d, 0x7a, 0x99, 255] }).collect();
    let wall = h.renderer.sprite_from_rgba(128, 86, &stripes, (0, 0));
    // The haze fades out towards its top edge: alpha is how much of the push a pixel gets.
    let haze: Vec<u8> = (0..40 * 30).flat_map(|i| [255, 255, 255, ((i / 40) as f32 / 29.0 * 255.0) as u8]).collect();
    let haze = h.renderer.sprite_from_rgba(40, 30, &haze, (0, 0));
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(48.0, 27.0));
    f.sprite(wall, Vec2::new(-16.0, -16.0));
    f.distort(haze, Vec2::new(8.0, 16.0), Distort::haze(2.5));
    f.distort_ring(Vec2::new(62.0, 28.0), 18.0, 6.0, 5.0);
    h.render();
    let (w, hgt, got) = h.renderer.read_final();
    if std::env::var("VOIDLITH_SHOTS").is_ok() {
        std::fs::create_dir_all("target/shots/07-distortion").unwrap();
        save_png("target/shots/07-distortion/golden_distortion.png", w, hgt, &got).unwrap();
        h.save_buffers("target/shots/07-distortion", "golden_distortion_").unwrap();
    }
    assert_golden("tests/golden/distortion.png", w, hgt, &got);
}

/// A striped wall with heat haze over all of it, for the test below.
#[derive(Clone)]
struct HazyWall {
    wall: Sprite,
    haze: Sprite,
}

impl HazyWall {
    fn init(ctx: &mut Ctx) -> Self {
        let stripes: Vec<u8> = (0..80 * 52).flat_map(|i| if (i % 80) / 4 % 2 == 0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let wall = ctx.gfx.sprite_from_rgba(80, 52, &stripes, (0, 0));
        let haze = ctx.gfx.sprite_from_rgba(64, 36, &[255; 64 * 36 * 4], (0, 0));
        HazyWall { wall, haze }
    }
}

impl Game for HazyWall {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
        frame.sprite(self.wall, Vec2::new(-8.0, -8.0));
        frame.distort(self.haze, Vec2::ZERO, Distort::Haze { strength: 2.0, wavelength: 8.0, speed: 1.0 });
    }
}

#[test]
fn heat_haze_moves_with_game_time_and_stops_with_it() {
    let mut cfg = Config::new("test");
    cfg.gfx = small();
    let mut h = HeadlessGame::new(&cfg, 1, HazyWall::init).unwrap();
    h.step();
    let before = h.engine.renderer.read_final();
    // The stripes are bent: some row no longer has its edges where the wall has them.
    let straight = |img: &(u32, u32, Vec<u8>)| (0..36).all(|y| (0..64).all(|x| px(img, x, y) == px(img, x, 0)));
    assert!(!straight(&before), "the haze did nothing");
    // A sixth of a second later the waves have risen and the picture differs.
    for _ in 0..10 {
        h.step();
    }
    let later = h.engine.renderer.read_final();
    assert_ne!(before.2, later.2, "the haze stood still");
    // After exactly one second (speed 1 is one wave per second) it is back where it started.
    for _ in 0..50 {
        h.step();
    }
    assert_eq!(before.2, h.engine.renderer.read_final().2, "the haze should repeat every second");
}

#[test]
fn effects_that_find_the_effect_table_full_are_counted_as_dropped() {
    // Four entries, and the first is the plain one that every sprite without an effect shares.
    let mut h = Headless::new(GfxConfig { max_fx: 4, ..small() }, 1).unwrap();
    let green = Color::hex(0x00ff00);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    f.sprite(Sprite::WHITE, Vec2::new(0.0, 0.0)).tint(green);
    f.sprite(Sprite::WHITE, Vec2::new(2.0, 0.0)).flash(Color::WHITE, 0.5);
    f.sprite(Sprite::WHITE, Vec2::new(4.0, 0.0)).emissive(1.0);
    f.sprite(Sprite::WHITE, Vec2::new(6.0, 0.0)).tint(green);
    f.sprite(Sprite::WHITE, Vec2::new(8.0, 0.0)).flash(Color::WHITE, 0.5);
    f.sprite(Sprite::WHITE, Vec2::new(10.0, 0.0)).emissive(1.0);
    // A sprite that loses several settings to the full table is one loss.
    f.sprite(Sprite::WHITE, Vec2::new(12.0, 0.0)).tint(green).flash(Color::WHITE, 0.5).emissive(1.0);
    h.render();
    assert_eq!(h.renderer.dropped(), 4);
    let img = h.renderer.read_final();
    assert_eq!(px(&img, 0, 0), [0, 255, 0]);
    assert_eq!(px(&img, 6, 0), [255, 255, 255], "a sprite whose tint was lost is still drawn, untinted");

    // A sprite dropped for want of room takes no effect entry from the sprites after it.
    let mut h = Headless::new(GfxConfig { max_sprites: 1, max_fx: 2, ..small() }, 1).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    f.sprite(Sprite::WHITE, Vec2::new(0.0, 0.0));
    f.sprite(Sprite::WHITE, Vec2::new(2.0, 0.0)).tint(green);
    f.ui_sprite(Sprite::WHITE, Vec2::new(4.0, 0.0)).tint(green);
    h.render();
    assert_eq!(h.renderer.dropped(), 1);
    assert_eq!(px(&h.read_output(), 4, 0), [0, 255, 0]);
}

#[test]
fn an_effect_table_larger_than_its_index_can_reach_never_reuses_the_plain_entry() {
    // Effect indices are 16-bit, so a table of more than 65,536 entries is cut to 65,536.
    let mut h = Headless::new(GfxConfig { max_fx: 70_000, max_sprites: 70_000, ..small() }, 1).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    for _ in 0..65_535 {
        f.sprite(Sprite::WHITE, Vec2::new(-100.0, -100.0)).tint(Color::hex(0x00ff00));
    }
    f.sprite(Sprite::WHITE, Vec2::new(10.0, 5.0));
    f.sprite(Sprite::WHITE, Vec2::new(-100.0, -100.0)).tint(Color::hex(0xff0000));
    h.render();
    assert_eq!(px(&h.renderer.read_final(), 10, 5), [255, 255, 255], "a sprite with no effect took another sprite's tint");
    assert_eq!(h.renderer.dropped(), 1);
}

#[test]
fn text_and_rings_past_their_buffers_are_counted_as_dropped() {
    let mut h = Headless::new(GfxConfig { max_overlay: 8, ..small() }, 1).unwrap();
    let mut f = h.renderer.begin_frame();
    // Twenty letters, each drawn twice (glyph and shadow), into an overlay of eight.
    f.ui_text(Vec2::new(2.0, 2.0), "ABCDEFGHIJKLMNOPQRST", Color::WHITE);
    h.render();
    assert_eq!(h.renderer.dropped(), 32);

    let mut f = h.renderer.begin_frame();
    for i in 0..20 {
        f.distort_ring(Vec2::new(i as f32, 0.0), 8.0, 2.0, 1.0);
    }
    h.render();
    assert_eq!(h.renderer.dropped(), 4, "there is room for 16 rings");

    // Text whose colour finds the effect table full is drawn plain, and that is a loss too.
    let mut h = Headless::new(GfxConfig { max_fx: 2, ..small() }, 1).unwrap();
    let mut f = h.renderer.begin_frame();
    f.ui_text(Vec2::new(2.0, 2.0), "A", Color::hex(0xff0000));
    h.render();
    assert_eq!(h.renderer.dropped(), 1);
}

#[test]
fn a_window_smaller_than_the_virtual_size_is_filtered_evenly() {
    let mut h = Headless::new(small(), 1).unwrap();
    // Columns of one pixel, white and black in turn, shown at half size.
    let stripes: Vec<u8> = (0..36).flat_map(|_| (0..64).flat_map(|x| if x % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] })).collect();
    let sprite = h.renderer.sprite_from_rgba(64, 36, &stripes, (0, 0));
    let out = h.renderer.gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("small window"),
        size: wgpu::Extent3d { width: 32, height: 18, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = out.create_view(&Default::default());
    for scaling in [Scaling::Fit, Scaling::Stretch] {
        h.renderer.settings.scaling = scaling;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(sprite, Vec2::ZERO);
        h.renderer.render(&view, (32, 18), &h.world);
        let img = (32, 18, h.renderer.gpu.read_rgba8(&out));
        // Each window pixel lies between a white and a black column and mixes them equally:
        // half brightness in linear light is 188 in sRGB.
        for (x, y) in [(0, 0), (5, 3), (16, 9), (31, 17)] {
            let c = px(&img, x, y);
            assert!(c.iter().all(|&v| v.abs_diff(188) <= 3), "{scaling:?} at ({x}, {y}): {c:?}");
        }
    }
}

#[test]
fn an_internal_image_too_large_for_the_distance_field_is_refused() {
    // Distance-field seeds are 16-bit floats, which hold whole pixels exactly only up to 2048.
    let err = Headless::new(GfxConfig { virtual_size: (2000, 36), guard: 32, ..small() }, 1).err().expect("a 2064-pixel internal image was accepted");
    assert!(err.contains("2048"), "{err}");
    assert!(Headless::new(GfxConfig { virtual_size: (1984, 36), guard: 32, ..small() }, 1).is_ok());
}

#[test]
fn y_sort_holds_for_tall_sprites_whose_bases_are_far_below_the_image() {
    // The internal image is 52 rows tall and starts at world y -8, so its bottom row is world 43.
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.set_layer(1, LayerCfg { y_sort: true, ..Default::default() });
    let bar = |h: &mut Headless, rgb: [u8; 3]| {
        let px: Vec<u8> = (0..4 * 120).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
        h.renderer.sprite_from_rgba(4, 120, &px, (0, 120))
    };
    let red = bar(&mut h, [255, 0, 0]);
    let blue = bar(&mut h, [0, 0, 255]);
    // Bases a screen height below the image and one row apart, recorded in both orders: the lower one is in front.
    for (red_base, blue_base) in [(96.0, 95.0), (95.0, 96.0), (60.0, 50.0), (30.0, 29.0)] {
        for red_first in [true, false] {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(32.0, 18.0));
            let mut put = |s: Sprite, base: f32| _ = f.sprite(s, Vec2::new(10.0, base)).layer(1);
            if red_first {
                put(red, red_base);
                put(blue, blue_base);
            } else {
                put(blue, blue_base);
                put(red, red_base);
            }
            h.render();
            let want = if red_base > blue_base { [255, 0, 0] } else { [0, 0, 255] };
            assert_eq!(px(&h.renderer.read_final(), 11, 20), want, "bases red {red_base}, blue {blue_base}, red recorded first: {red_first}");
        }
    }
}

#[test]
fn a_removed_or_swapped_terrain_draws_only_what_the_renderer_holds() {
    let mut h = Headless::new(small(), 1).unwrap();
    let draw = |h: &mut Headless| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        h.render();
        px(&h.renderer.read_final(), 10, 30)
    };
    h.world.create_terrain(64, 36, Vec2::ZERO, 10).generate(|_, y| (y >= 20).then_some([200, 0, 0, 255]));
    let red = draw(&mut h);
    assert!(red[0] > 100 && red[2] < 50, "the terrain is drawn: {red:?}");

    let first = h.world.terrain.take();
    assert!(!h.world.solid_point(Vec2::new(10.0, 30.0)));
    assert_eq!(draw(&mut h), [0, 0, 0], "a removed terrain is not drawn");

    h.world.create_terrain(64, 36, Vec2::ZERO, 10).generate(|_, y| (y >= 20).then_some([0, 0, 200, 255]));
    assert!(draw(&mut h)[2] > 100, "the second terrain is drawn");
    h.world.terrain = first;
    assert_eq!(draw(&mut h), red, "the first terrain, put back, is drawn as it was");
}

#[test]
fn terrain_gpu_mirror_handles_back_wall_updates_and_swaps() {
    let mut h = Headless::new(small(), 1).unwrap();
    let draw = |h: &mut Headless| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        h.render();
        h.renderer.read_final()
    };

    // First terrain: red back wall + custom near-transparent liquid on the left half.
    let t = h.world.create_terrain(64, 36, Vec2::ZERO, 10);
    t.back_dim = 1.0;
    let mut clear_def = MaterialDef::new("clear_liquid", Phase::Liquid, 100);
    clear_def.opacity = 0.05;
    let clear = t.define_material(clear_def).unwrap();
    t.generate_materials(|x, y| (x < 32 && y >= 10).then_some(([0, 0, 240, 255], clear)));
    t.generate_back(|_, _| Some([220, 40, 40]));

    let first_img = draw(&mut h);
    let back_red = px(&first_img, 48, 20);
    let through_liquid = px(&first_img, 16, 20);
    assert!(back_red[0] > 150 && back_red[2] < 60, "red back wall drawn: {back_red:?}");
    assert!(through_liquid[0] > 120, "custom see_through lets red back wall show through clear liquid: {through_liquid:?}");

    // Updating the back wall after first draw uploads the new back wall lazily.
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([40, 210, 40]));
    let updated_img = draw(&mut h);
    let back_green = px(&updated_img, 48, 20);
    let green_through_liquid = px(&updated_img, 16, 20);
    assert!(back_green[1] > 150 && back_green[0] < 60, "updated green back wall drawn: {back_green:?}");
    assert!(green_through_liquid[1] > 120, "liquid sees updated green back wall: {green_through_liquid:?}");

    // Swap in a second terrain of the same size with NO back wall: the first terrain's back wall must not leak.
    let first = h.world.terrain.take();
    h.world.create_terrain(64, 36, Vec2::ZERO, 10).generate(|_, y| (y >= 30).then_some([0, 0, 200, 255]));
    let second_img = draw(&mut h);
    assert_eq!(px(&second_img, 48, 20), [0, 0, 0], "second terrain with no back wall must not inherit first's back wall");

    // Put the first terrain back: both its updated green back wall and custom see_through table must re-upload cleanly.
    h.world.terrain = first;
    let restored_img = draw(&mut h);
    assert_eq!(px(&restored_img, 48, 20), back_green, "restored terrain draws its back wall");
    assert_eq!(px(&restored_img, 16, 20), green_through_liquid, "restored terrain keeps its custom see_through table");
}

#[test]
fn a_tile_edit_is_drawn_and_sends_only_the_changed_cell() {
    let mut h = Headless::new(small(), 1).unwrap();
    let i = load_tiled(&mut h.renderer, &mut h.world, "assets/level.tmj", Vec2::ZERO, 10).unwrap();
    let draw = |h: &mut Headless| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        h.render();
        h.renderer.read_final()
    };
    // The 8 by 8 pixels of a cell, as drawn.
    let cell = |img: &(u32, u32, Vec<u8>), tx: u32, ty: u32| -> Vec<[u8; 3]> { (0..64).map(|k| px(img, tx * 8 + k % 8, ty * 8 + k / 8)).collect() };
    let before = draw(&mut h);
    let layers = h.world.tilemaps[i].layers.len() as u32;
    assert_eq!(h.world.tilemaps[i].last_upload(), 60 * 24 * layers, "the first frame sends every cell of every layer");
    draw(&mut h);
    assert_eq!(h.world.tilemaps[i].last_upload(), 0, "a frame with no edit sends nothing");

    let map = &mut h.world.tilemaps[i];
    let brick = map.cell(1, 1, 0);
    map.set_cell(1, 3, 3, brick);
    let after = draw(&mut h);
    assert_eq!(h.world.tilemaps[i].last_upload(), 1, "one edit sends one cell");
    assert_ne!(cell(&after, 3, 3), cell(&before, 3, 3));
    assert_eq!(cell(&after, 3, 3), cell(&before, 1, 0), "the cell is drawn as the brick it was set to");

    let map = &mut h.world.tilemaps[i];
    map.set_cell(1, 3, 3, 0);
    let was = map.cell(1, 6, 2);
    map.set_cell(1, 6, 2, brick);
    map.set_cell(1, 6, 2, was);
    assert_eq!(draw(&mut h).2, before.2, "put back, the map is drawn as before");
    assert_eq!(h.world.tilemaps[i].last_upload(), 4 * 2, "two edits send the rectangle round them");
}

#[derive(Clone)]
struct Visitor {
    seen: Option<Vec<u8>>,
}

impl Game for Visitor {
    fn update(&mut self, _ctx: &mut Ctx) {}
    fn draw(&self, _frame: &mut Frame) {}
}

fn visitor_config(name: &str) -> Config {
    let mut cfg = Config::new(name);
    cfg.audio = false;
    cfg.gfx = small();
    cfg
}

#[test]
fn a_headless_game_has_no_player_folder_unless_given_one() {
    let game = HeadlessGame::without_gpu(&visitor_config("no-folder"), 1, |ctx| {
        ctx.user_files().write("a.txt", b"x").expect_err("a game with no folder cannot write");
        Visitor { seen: ctx.user_files().read("a.txt").unwrap() }
    })
    .unwrap();
    assert_eq!(game.engine.user_files().dir(), None);
    assert_eq!(game.engine.game.seen, None);
    assert_eq!(game.engine.user_files().read("a.txt"), Ok(None));
    assert!(game.engine.user_files().read("../escape").is_err());
}

#[test]
fn user_files_round_trip_in_a_given_folder() {
    let dir = std::env::temp_dir().join(format!("voidlith-user-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cfg = visitor_config("round-trip").user_dir(&dir);
    let game = HeadlessGame::without_gpu(&cfg, 1, |_| Visitor { seen: None }).unwrap();
    let files = game.engine.user_files();

    assert!(!dir.exists(), "nothing is made before the first write");
    assert_eq!(files.read("settings.json"), Ok(None));
    files.write("saves/slot1.sav", b"one").unwrap();
    files.write("saves/slot1.sav", b"two").unwrap();
    assert_eq!(files.read("saves/slot1.sav"), Ok(Some(b"two".to_vec())));
    assert!(dir.join("saves/slot1.sav").is_file());
    files.remove("saves/slot1.sav").unwrap();
    files.remove("saves/slot1.sav").unwrap();
    assert_eq!(files.read("saves/slot1.sav"), Ok(None));

    let again = HeadlessGame::without_gpu(&cfg, 1, |ctx| Visitor { seen: ctx.user_files().read("saves/slot1.sav").unwrap() }).unwrap();
    assert_eq!(again.engine.game.seen, None);
    std::fs::remove_dir_all(&dir).unwrap();
}
