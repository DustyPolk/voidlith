//! Image layers and tint colours of Tiled maps, drawn by the engine as Tiled draws them
//! (SPEC.md section 8.8). The maps and Tiled's own picture of images.tmx,
//! from `tmxrasterizer`, are made by `tests/assets/tiled/images/make.mjs`.

use voidlith::assets::decode_png;
use voidlith::headless::{Headless, HeadlessGame, save_png, skip_without_gpu};
use voidlith::prelude::*;
use voidlith::tiled::load_tiled;
use std::path::Path;

const DIR: &str = "tests/assets/tiled/images";

type Image = (u32, u32, Vec<u8>);

fn renderer(view: (u32, u32)) -> Headless {
    let mut h = Headless::new(GfxConfig { virtual_size: view, guard: 8, max_sprites: 1024, max_particles: 64, ..Default::default() }, 1).unwrap();
    h.renderer.settings = Settings::pixel_art();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.settings.ambient = Color::WHITE;
    h
}

fn shot(h: &mut Headless, at: Vec2) -> Image {
    shot_zoomed(h, at, 1.0)
}

fn shot_zoomed(h: &mut Headless, top_left: Vec2, zoom: f32) -> Image {
    let (w, hgt) = h.renderer.cfg.virtual_size;
    let size = Vec2::new(w as f32, hgt as f32);
    let mut f = h.renderer.begin_frame();
    f.camera(top_left + size * 0.5 / zoom);
    f.camera_zoom(zoom);
    drop(f);
    h.render();
    h.renderer.read_final()
}

fn load_png(path: &str) -> Image {
    decode_png(Path::new(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn px(img: &Image, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2], img.2[i + 3]]
}

fn save(name: &str, img: &Image) {
    std::fs::create_dir_all("target/shots/82c").unwrap();
    save_png(format!("target/shots/82c/{name}.png"), img.0, img.1, &img.2).unwrap();
    let big: Vec<u8> = (0..img.1 * 6).flat_map(|y| (0..img.0 * 6).flat_map(move |x| img.2[(((y / 6) * img.0 + x / 6) * 4) as usize..][..4].to_vec())).collect();
    save_png(format!("target/shots/82c/{name}_x6.png"), img.0 * 6, img.1 * 6, &big).unwrap();
}

fn tinted(c: u8, t: u8) -> i32 {
    (c as f32 * t as f32 / 255.0).round() as i32
}

fn near(a: [u8; 4], b: [u8; 3], tolerance: i32) -> bool {
    (0..3).all(|i| (a[i] as i32 - b[i] as i32).abs() <= tolerance)
}

fn matches_tiled(name: &str, ours: &Image, tiled: &Image, tolerance: i32) {
    save(name, ours);
    let mut want = vec![0u8; ours.2.len()];
    let mut wrong = Vec::new();
    let mut worst = 0;
    for y in 0..ours.1 {
        for x in 0..ours.0 {
            let t = px(tiled, x, y);
            let w = if t[3] == 0 { [0, 0, 0] } else { [t[0], t[1], t[2]] };
            let i = ((y * ours.0 + x) * 4) as usize;
            want[i..i + 4].copy_from_slice(&[w[0], w[1], w[2], 255]);
            let o = px(ours, x, y);
            worst = worst.max((0..3).map(|c| (o[c] as i32 - w[c] as i32).abs()).max().unwrap());
            if !near(o, w, tolerance) {
                wrong.push((x, y, [o[0], o[1], o[2]], w));
            }
        }
    }
    save(&format!("{name}_tiled"), &(ours.0, ours.1, want));
    println!("{name}: the worst channel differs from Tiled's by {worst}");
    assert!(wrong.is_empty(), "{name}: {} pixels differ from Tiled's picture by more than {tolerance}, the first (x, y, ours, Tiled's): {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
}

fn load(h: &mut Headless, map: &str) -> usize {
    load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join(map), Vec2::ZERO, 10).unwrap_or_else(|e| panic!("{e}"))
}

fn repeated(img: &Image, at: (i32, i32), repeat: (bool, bool), x: i32, y: i32) -> [u8; 3] {
    let (w, h) = (img.0 as i32, img.1 as i32);
    let (mut dx, mut dy) = (x - at.0, y - at.1);
    if repeat.0 {
        dx = dx.rem_euclid(w);
    }
    if repeat.1 {
        dy = dy.rem_euclid(h);
    }
    if dx < 0 || dy < 0 || dx >= w || dy >= h {
        return [0, 0, 0];
    }
    let p = px(img, dx as u32, dy as u32);
    if p[3] < 128 { [0, 0, 0] } else { [p[0], p[1], p[2]] }
}

#[test]
fn image_layers_and_tints_match_tiled() {
    if skip_without_gpu() {
        return;
    }
    let tiled = load_png(&format!("{DIR}/images.png"));
    for file in ["images.tmx", "images.tmj"] {
        let mut h = renderer((tiled.0, tiled.1));
        let index = load(&mut h, file);
        let map = &h.world.tilemaps[index];
        assert_eq!(map.images().len(), 2, "{file}: the sky and the hills");
        assert_eq!(map.images().iter().map(|i| i.layer).collect::<Vec<_>>(), [10, 11], "{file}");
        assert_eq!(map.layers[0].layer, 12, "{file}");
        let img = shot(&mut h, Vec2::ZERO);
        matches_tiled(&format!("images_{}", &file[7..]), &img, &tiled, 2);
    }
    let mut h = renderer((tiled.0, tiled.1));
    load(&mut h, "images.tmx");
    let img = shot(&mut h, Vec2::ZERO);
    save("images", &img);
    save("images_tiled", &tiled);
}

#[test]
fn a_repeated_image_layer_fills_the_view_at_any_camera() {
    if skip_without_gpu() {
        return;
    }
    let hills = load_png(&format!("{DIR}/hills.png"));
    let sky = load_png(&format!("{DIR}/sky.png"));
    let view = (64, 96);

    let mut h = renderer(view);
    load(&mut h, "strip.tmx");
    for (i, x) in [-1000, -37, 0, 5, 1000, 123_457].into_iter().enumerate() {
        let img = shot(&mut h, Vec2::new(x as f32, 0.0));
        if i == 4 {
            save("repeat-x", &img);
        }
        for sy in 0..view.1 as i32 {
            for sx in 0..view.0 as i32 {
                let want = repeated(&hills, (0, 40), (true, false), x + sx, sy);
                assert!(near(px(&img, sx as u32, sy as u32), want, 0), "camera x {x}: pixel ({sx}, {sy}) is {:?}, not {want:?}", px(&img, sx as u32, sy as u32));
            }
        }
        assert!((0..view.0).all(|sx| px(&img, sx, 62)[..3] != [0, 0, 0]), "camera x {x}: a column of the strip is missing");
    }

    let mut h = renderer(view);
    load(&mut h, "both.tmx");
    for (i, at) in [Vec2::new(-500.0, -300.0), Vec2::new(0.0, 0.0), Vec2::new(77.0, 1234.0)].into_iter().enumerate() {
        let img = shot(&mut h, at);
        if i == 0 {
            save("repeat-both", &img);
        }
        for sy in 0..view.1 as i32 {
            for sx in 0..view.0 as i32 {
                let want = repeated(&sky, (4, 6), (true, true), at.x as i32 + sx, at.y as i32 + sy);
                assert!(near(px(&img, sx as u32, sy as u32), want, 0), "camera {at}: pixel ({sx}, {sy}) is {:?}, not {want:?}", px(&img, sx as u32, sy as u32));
                assert_ne!(want, [0, 0, 0]);
            }
        }
    }
}

#[test]
fn a_repeated_image_layer_fills_the_view_at_any_zoom() {
    if skip_without_gpu() {
        return;
    }
    let view = (64, 96);
    #[derive(Clone, Copy)]
    enum Axis {
        Repeats,
        Once { opaque: (f32, f32), extent: (f32, f32) },
    }
    enum Seen {
        Picture,
        Sky,
        Edge,
    }
    use Axis::*;
    let cases = [
        ("strip.tmx", Vec2::new(-1000.0, 18.0), Repeats, Once { opaque: (56.0, 64.0), extent: (40.0, 64.0) }),
        ("column.tmx", Vec2::new(20.0, -300.0), Once { opaque: (40.0, 168.0), extent: (40.0, 168.0) }, Repeats),
        ("both.tmx", Vec2::new(-500.0, -300.0), Repeats, Repeats),
    ];
    for (map, at, band_x, band_y) in cases {
        let mut h = renderer(view);
        load(&mut h, map);
        for zoom in [1.0, 0.5, 0.25, 2.0] {
            let img = shot_zoomed(&mut h, at, zoom);
            save(&format!("zoom-{}-{zoom}", &map[..map.len() - 4]), &img);
            let place = |axis: Axis, from: f32, s: u32| match axis {
                Repeats => Seen::Picture,
                Once { opaque: (lo, hi), extent: (start, end) } => {
                    let (a, b) = (from + s as f32 / zoom, from + (s + 1) as f32 / zoom);
                    if a >= lo + 1.0 && b <= hi - 1.0 {
                        Seen::Picture
                    } else if b <= start - 1.0 || a >= end + 1.0 {
                        Seen::Sky
                    } else {
                        Seen::Edge
                    }
                }
            };
            let (mut drawn, mut sky) = (0, 0);
            for sy in 0..view.1 {
                for sx in 0..view.0 {
                    let p = px(&img, sx, sy);
                    match (place(band_x, at.x, sx), place(band_y, at.y, sy)) {
                        (Seen::Picture, Seen::Picture) => {
                            assert_ne!(p[..3], [0, 0, 0], "{map} at zoom {zoom}: pixel ({sx}, {sy}) is not drawn");
                            drawn += 1;
                        }
                        (Seen::Sky, _) | (_, Seen::Sky) => {
                            assert_eq!(p[..3], [0, 0, 0], "{map} at zoom {zoom}: pixel ({sx}, {sy}) is drawn outside the picture");
                            sky += 1;
                        }
                        _ => {}
                    }
                }
            }
            assert!(drawn > 0, "{map} at zoom {zoom}: the band is in view");
            println!("{map} at zoom {zoom}: {drawn} pixels drawn, {sky} pixels of sky beside the band");
        }
    }
}

#[test]
fn an_image_layer_moves_by_its_parallax() {
    if skip_without_gpu() {
        return;
    }
    let mut h = renderer((128, 96));
    load(&mut h, "parallax.tmx");
    let first = shot(&mut h, Vec2::ZERO);
    let second = shot(&mut h, Vec2::new(100.0, 0.0));
    save("parallax", &second);
    let left = |img: &Image| (0..img.0).find(|&x| (0..img.1).any(|y| px(img, x, y)[..3] != [0, 0, 0])).expect("the picture is in view");
    let (a, b) = (left(&first), left(&second));
    assert_eq!(a - b, 50, "the camera moved 100 pixels and the picture {} on screen", a - b);
    for y in 0..96 {
        for x in 0..32 {
            assert_eq!(px(&first, a + x, y), px(&second, b + x, y), "column {x}, row {y}");
        }
    }
    let down = shot(&mut h, Vec2::new(0.0, 8.0));
    let top = |img: &Image| (0..img.1).find(|&y| (0..img.0).any(|x| px(img, x, y)[..3] != [0, 0, 0])).unwrap();
    assert_eq!(top(&first) - top(&down), 8);
}

#[test]
fn a_group_tint_multiplies_into_its_layers() {
    if skip_without_gpu() {
        return;
    }
    let ground = load_png("tests/assets/tiled/tall/ground.png");
    let mut h = renderer((128, 96));
    load(&mut h, "images.tmx");
    let img = shot(&mut h, Vec2::ZERO);
    save("group-tint", &img);
    let mut checked = 0;
    for (col, row) in [(0, 8), (1, 9), (2, 10), (3, 11), (5, 8), (6, 9)] {
        let tile = if (col * 7 + row * 3) % 5 == 0 { 1 } else { 0 };
        for y in 0..8 {
            for x in 0..8 {
                let c = px(&ground, tile * 8 + x, y);
                let want = [
                    tinted(tinted(c[0], 0x80) as u8, 0xff),
                    tinted(tinted(c[1], 0xff) as u8, 0x80),
                    tinted(tinted(c[2], 0xff) as u8, 0x80),
                ]
                .map(|v| v.clamp(0, 255) as u8);
                let at = px(&img, col * 8 + x, row * 8 + y);
                assert!(near(at, want, 2), "cell ({col}, {row}) pixel ({x}, {y}) is {at:?}, not {want:?} (tile {tile} pixel {c:?})");
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 6 * 64);
}

#[test]
fn a_tinted_object_layer_tints_its_tile_objects() {
    if skip_without_gpu() {
        return;
    }
    let trees = load_png("tests/assets/tiled/tall/trees.png");
    let mut h = renderer((128, 96));
    let index = load(&mut h, "images.tmx");
    let objects = &h.world.tilemaps[index].objects;
    assert_eq!(objects.len(), 3);
    assert!(objects.iter().all(|o| o.tint[3] == 1.0 && o.tint[0] < 1.0 && o.tint[2] == 1.0), "{:?}", objects.iter().map(|o| o.tint).collect::<Vec<_>>());
    let spots: Vec<_> = objects.iter().map(|o| (o.pos.x as u32, o.pos.y as u32, o.name.clone())).collect();
    let img = shot(&mut h, Vec2::ZERO);
    save("object-tint", &img);
    let mut total = 0;
    for (ox, oy, name) in spots {
        let tile = if name == "pine" { 1 } else { 0 };
        let (mut seen, mut want, mut n) = ([0f32; 3], [0f32; 3], 0);
        for y in 0..16 {
            for x in 0..8 {
                let c = px(&trees, tile * 8 + x, y);
                if c[3] != 255 {
                    continue;
                }
                let at = px(&img, ox + x, oy + y);
                for k in 0..3 {
                    seen[k] += at[k] as f32;
                    want[k] += tinted(c[k], [0x80, 0x80, 0xff][k]) as f32;
                }
                n += 1;
            }
        }
        assert!(n > 20, "{name}: the picture shows opaque pixels");
        for k in 0..3 {
            assert!((seen[k] - want[k]).abs() / n as f32 <= 2.0, "{name}: channel {k} of the region averages {} against the untinted mean times the tint, {}", seen[k] / n as f32, want[k] / n as f32);
        }
        total += n;
    }
    assert!(total > 100);
}

#[test]
fn an_image_layer_with_opacity_dithers_in_its_tint_and_a_hidden_one_draws_nothing() {
    if skip_without_gpu() {
        return;
    }
    let hills = load_png(&format!("{DIR}/hills.png"));
    let mut h = renderer((64, 96));
    load(&mut h, "opacity.tmx");
    let img = shot(&mut h, Vec2::ZERO);
    save("opacity-hidden", &img);
    let (mut opaque, mut shown) = (0, 0);
    for y in 0..24 {
        for x in 0..32 {
            let c = px(&hills, x, y);
            if c[3] != 255 {
                assert_eq!(px(&img, x, 8 + y)[..3], [0, 0, 0], "clear pixels stay clear");
                continue;
            }
            opaque += 1;
            let at = px(&img, x, 8 + y);
            if at[..3] != [0, 0, 0] {
                shown += 1;
                let want = [tinted(c[0], 0xff), tinted(c[1], 0x80), tinted(c[2], 0x80)].map(|v| v as u8);
                assert!(near(at, want, 2), "({x}, {y}) is {at:?}, not {want:?}");
            }
        }
    }
    assert!((shown as f32 / opaque as f32 - 0.5).abs() < 0.08, "{shown} of {opaque} pixels show");
    for y in 48..72 {
        for x in 0..64 {
            assert_eq!(px(&img, x, y)[..3], [0, 0, 0], "the hidden layer draws no pixel at ({x}, {y})");
        }
    }
}

#[test]
fn an_image_too_large_for_the_atlas_is_reported_once() {
    if skip_without_gpu() {
        return;
    }
    #[derive(Clone)]
    struct Level;
    impl Game for Level {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(64.0, 48.0));
        }
    }
    let mut cfg = Config::new("wide").virtual_size(128, 96);
    cfg.gfx.atlas_page_size = 1024;
    let mut h = HeadlessGame::new(&cfg, 1, |ctx| {
        ctx.assets.load_tiled(ctx.gfx, &mut ctx.sim.world, Path::new(DIR).join("wide.tmx"), Vec2::ZERO, 10).unwrap();
        Level
    })
    .unwrap();
    h.step_ticks(2);
    h.render();
    let errors = h.engine.diagnostics().asset_errors;
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("image layer 'wide'") && errors[0].contains("4096x8"), "{}", errors[0]);
    assert!(h.engine.world.tilemaps[0].images().is_empty(), "the picture is left out");
    let (w, hgt, rgba) = h.read_output();
    let img = (w, hgt, rgba);
    save("oversized", &img);
    let ground = (0..w).filter(|&x| px(&img, x, 90)[..3] != [0, 0, 0]).count();
    assert_eq!(ground, w as usize, "the ground layer shows along its row");
    assert_eq!(px(&img, 10, 12)[..3], [0, 0, 0], "nothing of the wide picture is drawn");
}

#[derive(Clone)]
struct Still;

impl Game for Still {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

fn map_game(map: &str, atlas_page_size: u32) -> HeadlessGame<Still> {
    let mut cfg = Config::new("saves").virtual_size(64, 64);
    (cfg.gfx.atlas_page_size, cfg.gfx.atlas_pages) = (atlas_page_size, 64);
    let path = Path::new(DIR).join(map);
    let mut g = HeadlessGame::new(&cfg, 1, move |ctx| {
        ctx.assets.load_tiled(ctx.gfx, &mut ctx.sim.world, &path, Vec2::ZERO, 10).unwrap();
        Still
    })
    .unwrap();
    g.step();
    g
}

#[test]
fn world_saves_load_whatever_pictures_the_map_has() {
    if skip_without_gpu() {
        return;
    }
    for map in ["strip.tmx", "tinted.tmx"] {
        let old = voidlith::save::WorldSave::read_file(format!("{DIR}/{}.39ae00b1.vlsave", &map[..map.len() - 4])).unwrap();
        let mut g = map_game(map, 2048);
        g.engine.load_world(&old).unwrap_or_else(|e| panic!("{map}: a save from before image layers and tints is refused: {e}"));
        let own = g.engine.save_world().unwrap();
        g.engine.load_world(&own).unwrap_or_else(|e| panic!("{map}: its own save is refused: {e}"));
    }
    let mut fits = map_game("strip.tmx", 2048);
    let mut too_small = map_game("strip.tmx", 16);
    assert_eq!(fits.engine.world.tilemaps[0].images().len(), 1, "the hills fit a page of 2048");
    assert!(too_small.engine.world.tilemaps[0].images().is_empty(), "the hills do not fit a page of 16");
    let (fitted, left_out) = (fits.engine.save_world().unwrap(), too_small.engine.save_world().unwrap());
    too_small.engine.load_world(&fitted).unwrap_or_else(|e| panic!("a save made where the picture fitted is refused where it does not: {e}"));
    fits.engine.load_world(&left_out).unwrap_or_else(|e| panic!("a save made where the picture did not fit is refused where it does: {e}"));
}

#[test]
fn an_unreadable_image_layer_picture_leaves_out_its_layer() {
    if skip_without_gpu() {
        return;
    }
    let mut g = map_game("unreadable.tmx", 2048);
    g.step();
    let errors = g.engine.diagnostics().asset_errors;
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].contains("image layer 'missing' is not drawn") && errors[0].contains("nothere.png"), "{}", errors[0]);
    assert!(errors[1].contains("image layer 'photo' is not drawn") && errors[1].contains("photo.jpg"), "{}", errors[1]);
    let map = &g.engine.world.tilemaps[0];
    assert!(map.is_loaded() && map.images().is_empty(), "the map loads without the two pictures");
    assert_eq!(map.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["ground"]);

    let mut level = map_game("tinted.tmx", 2048);
    level.engine.enter_level(format!("{DIR}/unreadable.tmx"), "").unwrap_or_else(|e| panic!("the level is refused: {e}"));
    let map = level.engine.world.tilemaps.iter().find(|m| m.is_loaded()).expect("the level's map is loaded");
    assert_eq!(map.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["ground"]);
}
