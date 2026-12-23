//! The glow of terrain and tiles in the light the game reads (SPEC.md section 9.4): `light_at` adds what glowing terrain and tile pixels within reach give a
//! point, as global illumination spreads it, from a coarse summary refreshed where pixels
//! changed.

#[path = "../examples/showcase.rs"]
#[allow(dead_code)]
mod showcase;

use voidlith::gfx::{BufferView, Gi};
use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::headless::{HeadlessGame, save_png};
use voidlith::prelude::*;
use voidlith::engine::tuning::TuneValue;

/// A light as the buffer inspector shows the light buffer: soft-clipped above 1 as the
/// shader's `soft_clip` does, in sRGB bytes, its three channels summed.
fn shown(c: Color) -> u32 {
    let peak = c.r.max(c.g).max(c.b);
    let mut v = [c.r, c.g, c.b];
    if peak > 1.0 {
        let t = ((peak - 1.0) * 0.35).clamp(0.0, 1.0);
        v = v.map(|x| x / peak * (1.0 - t) + t);
    }
    let [r, g, b] = Color::linear(v[0], v[1], v[2]).to_rgb8();
    r as u32 + g as u32 + b as u32
}

/// The light exhibit's cave, from (0, 70) to (170, 160), each pixel four times over.
fn cave(px: &[u8], w: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 70 * 4..160 * 4 {
        for x in 0..170 * 4 {
            let i = (((y / 4) * w + x / 4) * 4) as usize;
            out.extend_from_slice(&px[i..i + 4]);
        }
    }
    out
}

/// Sixteen points of the cave's back wall, one at each of sixteen even steps of brightness
/// in the drawn light buffer, from its darkest to its brightest: chosen from that picture
/// alone, at least 16 pixels apart (across plus down), 3 from rock, off the player, and 8
/// or more from anything that glows. Nearer a glow, radiance cascades light a point less
/// than it should: its probes are 8 pixels apart where their rays reach 5 to 21 pixels.
const POINTS: [(u32, u32); 16] = [
    (14, 124),
    (40, 146),
    (14, 90),
    (28, 122),
    (38, 128),
    (18, 104),
    (50, 132),
    (34, 108),
    (136, 112),
    (50, 114),
    (124, 116),
    (44, 92),
    (116, 98),
    (108, 106),
    (72, 104),
    (86, 100),
];

#[test]
fn the_light_read_in_the_showcase_cave_follows_the_drawn_order() {
    let mut h = showcase::headless().unwrap();
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    // The exhibit's lamps are drawn by `draw` with `frame.light`, which the game cannot
    // read: they are turned down, and the cave is lit only by what glows in it.
    h.engine.tuning.set("lamp.intensity", TuneValue::Number(0.0)).unwrap();
    for _ in 0..60 {
        h.step();
    }
    assert!(h.engine.game.switches.gi, "global illumination draws the glow");
    // The first reading works out the glow of the whole terrain.
    let start = std::time::Instant::now();
    h.engine.light_at(Vec2::new(80.0, 120.0));
    let t = h.engine.world.terrain.as_ref().unwrap();
    println!("the first reading: {:.2} ms for {:?} pixels, {} cells", start.elapsed().as_secs_f64() * 1e3, t.size(), t.glow_cells_refreshed());
    assert_eq!(h.engine.game.cam.view_rect().0, Vec2::ZERO, "the view's pixels are the world's");
    let (w, vh, px) = h.engine.renderer.read_buffer(BufferView::Light);
    let drawn = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        px[i] as u32 + px[i + 1] as u32 + px[i + 2] as u32
    };
    let read = |x: u32, y: u32| shown(h.engine.light_at(Vec2::new(x as f32 + 0.5, y as f32 + 0.5)));

    // Pictures: the light buffer and the light read, side by side as files.
    let dir = "target/shots/67c3";
    std::fs::create_dir_all(dir).unwrap();
    let mut ours = Vec::with_capacity(px.len());
    for y in 0..vh {
        for x in 0..w {
            let c = h.engine.light_at(Vec2::new(x as f32 + 0.5, y as f32 + 0.5));
            let peak = c.r.max(c.g).max(c.b);
            let t = if peak > 1.0 { ((peak - 1.0) * 0.35).clamp(0.0, 1.0) } else { 0.0 };
            let s = if peak > 1.0 { 1.0 / peak } else { 1.0 };
            let [r, g, b] = Color::linear(c.r * s * (1.0 - t) + t, c.g * s * (1.0 - t) + t, c.b * s * (1.0 - t) + t).to_rgb8();
            ours.extend_from_slice(&[r, g, b, 255]);
        }
    }
    save_png(format!("{dir}/cave_light_buffer.png"), 170 * 4, 90 * 4, &cave(&px, w)).unwrap();
    save_png(format!("{dir}/cave_light_read.png"), 170 * 4, 90 * 4, &cave(&ours, w)).unwrap();
    h.save_final(format!("{dir}/cave.png")).unwrap();

    let values: Vec<(u32, u32)> = POINTS.iter().map(|&(x, y)| (drawn(x, y), read(x, y))).collect();
    let mut swapped = Vec::new();
    for i in 0..values.len() {
        for j in i + 1..values.len() {
            let (a, b) = (values[i], values[j]);
            if (a.0 as i64 - b.0 as i64) * (a.1 as i64 - b.1 as i64) < 0 {
                swapped.push((POINTS[i], POINTS[j]));
            }
        }
    }
    println!("drawn and read at the 16 points: {values:?}; swapped: {swapped:?}");
    assert!(swapped.len() <= 2, "{} pairs swapped: {swapped:?}\n{values:?}", swapped.len());
    // The glow is what lights the cave: without it, every point reads the same ambient light.
    assert!(values.iter().all(|v| v.1 > shown(Color::linear(0.03, 0.03, 0.05)) + 100), "{values:?}");
}

const W: u32 = 160;
const H: u32 = 96;
const AMBIENT: Color = Color::linear(0.02, 0.02, 0.03);

fn config() -> Config {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    cfg
}

/// A dark room of rock, a lit back wall to show light, and a wall from x 100 to 106.
#[derive(Clone)]
struct Room;

impl Room {
    fn init(ctx: &mut Ctx) -> Self {
        let s = &mut ctx.gfx.settings;
        s.lighting = true;
        s.ambient = AMBIENT;
        s.gi = Gi::radiance_cascades();
        (s.sky_top, s.sky_bottom) = (Color::BLACK, Color::BLACK);
        ctx.world.keep_edits(100_000);
        let t = ctx.world.create_terrain(W + 16, H + 16, Vec2::new(-8.0, -8.0), 10);
        t.generate_materials(|x, y| {
            let (x, y) = (x as i32 - 8, y as i32 - 8);
            (!(8..80).contains(&y) || x < 6 || x >= W as i32 - 6 || (100..106).contains(&x)).then_some(([120, 110, 100, 255], Material::Rock))
        });
        ctx.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([180, 180, 190]));
        Room
    }
}

impl Game for Room {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
}

/// The light buffer at a world point of `Room`, its three channels summed.
fn drawn(h: &HeadlessGame<Room>, p: Vec2) -> u32 {
    let (w, _, px) = h.engine.renderer.read_buffer(BufferView::Light);
    let i = (((p.y as u32 + 8) * w + p.x as u32 + 8) * 4) as usize;
    px[i] as u32 + px[i + 1] as u32 + px[i + 2] as u32
}

#[test]
fn lava_poured_beside_a_point_raises_the_light_read_there() {
    let mut h = HeadlessGame::new(&config(), 1, Room::init).unwrap();
    h.step();
    let (point, behind) = (Vec2::new(60.0, 60.0), Vec2::new(120.0, 60.0));
    let dark = h.engine.light_at(point);
    assert!((dark.luma() - AMBIENT.luma()).abs() < 1e-4, "only the ambient light before: {dark:?}");
    let (drawn_dark, drawn_behind_dark) = (drawn(&h, point), drawn(&h, behind));
    let saved = h.engine.snapshot();

    // A pool of lava on the floor, below the point and left of the wall.
    let t = h.engine.world.terrain.as_mut().unwrap();
    t.paint_material(Vec2::new(60.0, 78.0), 6.0, [240, 100, 30, 255], Material::Lava);
    let lit = h.engine.light_at(point);
    assert!(lit.luma() > dark.luma() + 0.05, "the lava lights the point at once: {dark:?} then {lit:?}");
    assert!(lit.r > lit.g && lit.g > lit.b, "in the lava's colour: {lit:?}");
    // The wall stands between the lava and a point beyond it.
    assert!((h.engine.light_at(behind).luma() - AMBIENT.luma()).abs() < 1e-4, "{:?}", h.engine.light_at(behind));

    // The drawn picture agrees, once global illumination has drawn it.
    for _ in 0..3 {
        h.step();
    }
    let lit_now = h.engine.light_at(point);
    assert!(lit_now.luma() > dark.luma() + 0.05, "still lit while it settles: {lit_now:?}");
    assert!(drawn(&h, point) > drawn_dark + 30, "drawn: {} then {}", drawn_dark, drawn(&h, point));
    assert!(drawn(&h, behind) <= drawn_behind_dark + 6, "drawn behind the wall: {} then {}", drawn_behind_dark, drawn(&h, behind));
    std::fs::create_dir_all("target/shots/67c3").unwrap();
    h.save_final("target/shots/67c3/lava.png").unwrap();

    // A rewind takes the lava away, and the light with it.
    h.engine.restore(&saved).unwrap();
    assert_eq!(h.engine.light_at(point), dark);
}

#[test]
fn only_the_cells_where_pixels_changed_are_worked_out_again() {
    let mut h = HeadlessGame::new(&config(), 1, Room::init).unwrap();
    let t = h.engine.world.terrain.as_ref().unwrap();
    assert_eq!(t.glow_cells_refreshed(), 0, "nothing until the first reading");
    let (tw, th) = t.size();
    h.engine.light_at(Vec2::new(60.0, 60.0));
    let all = (tw.div_ceil(8) * th.div_ceil(8)) as u64;
    assert_eq!(h.engine.world.terrain.as_ref().unwrap().glow_cells_refreshed(), all);
    // A reading with nothing changed works nothing out.
    h.engine.light_at(Vec2::new(20.0, 30.0));
    assert_eq!(h.engine.world.terrain.as_ref().unwrap().glow_cells_refreshed(), all);
    // A hole dug 6 pixels across: the cells it touches and their neighbours, no more.
    let t = h.engine.world.terrain.as_mut().unwrap();
    t.carve_circle(Vec2::new(40.0, 82.0), 3.0, |_| {});
    h.engine.light_at(Vec2::new(60.0, 60.0));
    let again = h.engine.world.terrain.as_ref().unwrap().glow_cells_refreshed() - all;
    assert!((1..=9).contains(&again), "{again} cells worked out again");
}

/// A glowing tile: green, every pixel glowing.
fn glowing_tile(gfx: &mut voidlith::gfx::Renderer) -> Sprite {
    let rgba = [60u8, 220, 90, 255].repeat(64);
    let aux = [128u8, 128, 255, 0].repeat(64);
    gfx.add_sprite(8, 8, &rgba, Some(&aux), (0, 0)).unwrap()
}

#[test]
fn a_glowing_tile_lights_the_point_beside_it_while_its_layer_shows() {
    let mut h = HeadlessGame::new(&config(), 1, Room::init).unwrap();
    h.step();
    let point = Vec2::new(40.0, 50.0);
    let dark = h.engine.light_at(point);
    let tile = glowing_tile(&mut h.engine.renderer);
    // A row of three tiles on the floor, below the point.
    let mut cells = vec![0u32; 10 * 10];
    for x in 3..6 {
        cells[9 * 10 + x] = encode_cell(Some(tile), 0, false);
    }
    let map = h.engine.world.add_tilemap(Vec2::ZERO, (10, 10), (8, 8), vec![LayerDesc { name: "glow".into(), layer: 12, cells, ..Default::default() }], Vec::new());
    let lit = h.engine.light_at(point);
    assert!(lit.luma() > dark.luma() + 0.05 && lit.g > lit.r && lit.g > lit.b, "{dark:?} then {lit:?}");
    // Taking a tile away dims it; hiding the layer leaves the dark.
    h.engine.world.tilemaps[map].set_cell(0, 4, 9, 0);
    let fewer = h.engine.light_at(point);
    assert!(fewer.luma() < lit.luma() && fewer.luma() > dark.luma(), "{fewer:?}");
    h.engine.world.tilemaps[map].layers[0].visible = false;
    assert_eq!(h.engine.light_at(point), dark);
    h.engine.world.tilemaps[map].layers[0].visible = true;
    assert_eq!(h.engine.light_at(point), fewer);
    for _ in 0..3 {
        h.step();
    }
    h.save_final("target/shots/67c3/tiles.png").ok();
}

#[test]
fn one_reading_beside_a_lava_pool_is_cheap() {
    let mut h = HeadlessGame::new(&config(), 1, Room::init).unwrap();
    let t = h.engine.world.terrain.as_mut().unwrap();
    // A pool 40 pixels wide on the floor, and a crack of lava in the ceiling.
    for x in (30..70).step_by(4) {
        t.paint_material(Vec2::new(x as f32, 78.0), 3.0, [240, 100, 30, 255], Material::Lava);
    }
    t.paint_material(Vec2::new(130.0, 10.0), 3.0, [240, 100, 30, 255], Material::Lava);
    let p = Vec2::new(50.0, 50.0);
    h.engine.light_at(p);
    let mut sum = 0.0;
    let mut batch = |n: u32| {
        let start = std::time::Instant::now();
        for i in 0..n {
            sum += h.engine.light_at(p + Vec2::new((i % 3) as f32, 0.0)).luma();
        }
        start.elapsed().as_secs_f64() * 1e6 / n as f64
    };
    batch(200);
    let mut times: Vec<f64> = (0..5).map(|_| batch(1_000)).collect();
    times.sort_by(f64::total_cmp);
    let each = times[2];
    // What a refresh of one cell costs: a pixel changed, then a reading.
    let start = std::time::Instant::now();
    let n = 1_000;
    for i in 0..n {
        let t = h.engine.world.terrain.as_mut().unwrap();
        t.paint_material(Vec2::new(20.0 + (i % 50) as f32, 40.0), 0.5, [80, 80, 80, 255], Material::Rock);
        sum += h.engine.light_at(p).luma();
    }
    let refresh = start.elapsed().as_secs_f64() * 1e6 / n as f64 - each;
    println!("light_at beside a lava pool: {each:.2} µs a call (batches {times:.2?}); a refresh after one pixel changed: {refresh:.2} µs (sum {sum})");
    if !cfg!(debug_assertions) {
        assert!(each < 10.0, "{each} µs a call");
    }
}
