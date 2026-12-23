//! Infinite and very large maps (SPEC.md sections 8.8 and 17.1): Tiled's
//! infinite maps, whose layers are stored in chunks and reach negative coordinates, load;
//! a layer of any size is kept, uploaded and drawn in chunks of 256 by 256 tiles, of which
//! only those in view are drawn; and solidity, collision, occluders, edits and animated
//! tiles work across the chunks' borders. The maps in `tests/assets/tiled/infinite` were
//! saved by Tiled 1.12 itself, by `make.js` there.

use voidlith::world::tilemap::{CHUNK, FLIP_H, LayerDesc, SOLID, TileAnimation, TileFrame, encode_cell};
use voidlith::headless::{Headless, HeadlessGame, save_png};
use voidlith::prelude::*;
use voidlith::assets::Assets;
use voidlith::tiled::load_tiled;
use std::path::{Path, PathBuf};

const DIR: &str = "tests/assets/tiled/infinite";

/// The one infinite map, in each layer format, as `.tmx` and as `.tmj`.
const FORMATS: &[&str] = &[
    "map_csv.tmj", "map_base64.tmj", "map_zlib.tmj", "map_gzip.tmj", "map_zstd.tmj", "map_csv.tmx", "map_base64.tmx", "map_zlib.tmx", "map_gzip.tmx",
    "map_zstd.tmx", "map_xml.tmx",
];

type Image = (u32, u32, Vec<u8>);

fn renderer(size: (u32, u32)) -> Headless {
    let cfg = GfxConfig { virtual_size: size, guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.settings.ambient = Color::WHITE;
    h
}

fn shot(h: &mut Headless, camera: Vec2) -> Image {
    h.renderer.begin_frame().camera(camera);
    h.render();
    h.renderer.read_final()
}

fn save(name: &str, img: &Image) {
    std::fs::create_dir_all("target/shots/73b").unwrap();
    save_png(format!("target/shots/73b/{name}.png"), img.0, img.1, &img.2).unwrap();
}

fn at(img: &Image, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

/// Everything the loader read from a map, over its whole extent in map coordinates.
fn summary(h: &Headless, index: usize) -> String {
    let map = &h.world.tilemaps[index];
    let (sx, sy) = map.start();
    let mut out = format!("start {:?} size {:?} origin {} animations {}\n", map.start(), map.size, map.origin, map.animation_count());
    for (i, l) in map.layers.iter().enumerate() {
        let cells: Vec<u32> = (sy..sy + map.size.1 as i32).flat_map(|y| (sx..sx + map.size.0 as i32).map(move |x| (x, y))).map(|(x, y)| map.cell(i, x, y)).collect();
        out += &format!("layer {} offset {} cells {cells:?}\n", l.name, l.offset);
    }
    for o in &map.objects {
        out += &format!("object {} class {} at {}\n", o.name, o.class, o.pos);
    }
    out
}

#[test]
fn an_infinite_map_reads_back_its_cells_at_negative_coordinates_in_every_format() {
    let origin = Vec2::new(100.0, 50.0);
    let mut first: Option<(String, Image)> = None;
    for name in FORMATS {
        let mut h = renderer((32, 20));
        let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join(name), origin, 10).unwrap_or_else(|e| panic!("{name}: {e}"));
        let text = summary(&h, index);
        // The camera on the mark at (-5, -3), whose cell lies 20 and 12 pixels before the origin.
        let img = shot(&mut h, origin + Vec2::new(-18.0, -10.0));
        match &first {
            None => {
                save("infinite", &img);
                first = Some((text, img));
            }
            Some((want, want_img)) => {
                assert_eq!(&text, want, "{name} reads differently from {}", FORMATS[0]);
                assert!(img == *want_img, "{name} draws differently from {}", FORMATS[0]);
            }
        }
    }
    let (_, img) = first.unwrap();
    // The mark's tile fills the middle of the screen; the cells round it are empty.
    assert_ne!(at(&img, 16, 10), [0, 0, 0], "the tile at (-5, -3) is drawn");
    assert_eq!(at(&img, 6, 10), [0, 0, 0]);

    let mut h = renderer((32, 20));
    let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("map_zstd.tmx"), origin, 10).unwrap();
    let map = &h.world.tilemaps[index];
    // The chunks reach from (-48, -32) to (64, 48): the map is kept from there.
    assert_eq!((map.start(), map.size), ((-48, -32), (112, 80)));
    assert_eq!(map.origin, origin + Vec2::new(-48.0 * 4.0, -32.0 * 4.0), "the map's top-left corner lies where Tiled draws cell (-48, -32)");
    let id = |v: u32| v & 0xffff;
    assert_ne!(id(map.cell(0, -5, -3)), 0, "the mark at (-5, -3)");
    assert_eq!(map.cell(0, -5, -2), 0);
    assert_eq!(map.cell(0, -33, -20) & FLIP_H, FLIP_H, "the flipped mark at (-33, -20)");
    assert_ne!(id(map.cell(0, 50, 37)), 0, "the mark far to the right and down");
    assert_ne!(id(map.cell(1, -1, -1)), 0, "the deco layer's animated tile");
    assert_eq!(map.animation_count(), 1);
    assert_eq!((map.cell(0, -49, 3), map.cell(0, 1000, 3), map.cell(0, 0, -1000)), (0, 0, 0), "outside the map is empty");
    // The floor of solid tiles from x = -40 to 39 on row 3.
    for x in -40..40 {
        assert_eq!(map.cell(0, x, 3) & SOLID, SOLID, "floor at {x}");
        assert!(map.solid_at(x, 3));
    }
    assert!(!map.solid_at(-41, 3) && !map.solid_at(40, 3));
    // In the world, the floor's cell (-40, 3) is at 160 pixels before the origin.
    assert!(h.world.solid_point(origin + Vec2::new(-160.0 + 1.0, 13.0)));
    assert!(!h.world.solid_point(origin + Vec2::new(-164.0 + 1.0, 13.0)));
    // Objects keep Tiled's positions, from its cell (0, 0) at the origin.
    let hero = &map.objects[0];
    assert_eq!((hero.name.as_str(), hero.pos), ("hero", origin + Vec2::new(-20.0, -8.0)));

    // A cell at negative coordinates can be changed and read back.
    let mark = map.cell(0, -5, -3);
    let map = &mut h.world.tilemaps[index];
    map.set_cell(0, -47, -31, mark);
    assert_eq!(map.cell(0, -47, -31), mark);
    map.set_cell(0, -100, 0, mark);
    assert_eq!(map.cell(0, -100, 0), 0, "a cell outside the map is not changed");
}

#[test]
fn an_infinite_map_reloads_when_saved() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("tiled_chunks_reload");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(Path::new(DIR).join("map_csv.tmj"), dir.join("map.tmj")).unwrap();
    std::fs::copy(Path::new(DIR).join("../tiles.png"), dir.join("tiles.png")).unwrap();
    let text = std::fs::read_to_string(dir.join("map.tmj")).unwrap().replace(r"..\/tiles.png", "tiles.png");
    std::fs::write(dir.join("map.tmj"), &text).unwrap();

    let mut h = renderer((32, 20));
    let mut assets = Assets::default();
    let index = assets.load_tiled(&mut h.renderer, &mut h.world, dir.join("map.tmj"), Vec2::ZERO, 10).unwrap();
    assert_eq!(h.world.tilemaps[index].start(), (-48, -32));

    // Saved again without its far chunk at (48, 32): the map shrinks to the chunks left.
    let mut doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    let chunks = doc["layers"][0]["chunks"].as_array_mut().unwrap();
    chunks.retain(|c| c["x"] != 48);
    std::fs::write(dir.join("map.tmj"), doc.to_string()).unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::File::options().write(true).open(dir.join("map.tmj")).unwrap().set_modified(later).unwrap();
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    let map = &h.world.tilemaps[index];
    assert_eq!((map.start(), map.size), ((-48, -32), (96, 48)));
    assert_eq!(map.cell(0, 50, 37), 0);
    assert_ne!(map.cell(0, -5, -3) & 0xffff, 0);
    assert!(map.solid_at(-40, 3));
}

/// Four 4 by 4 tiles: grey rock, a red mark, a blue mark and a green one.
fn tiles(gfx: &mut Renderer) -> [Sprite; 4] {
    let tile = |gfx: &mut Renderer, c: u32| gfx.sprite_from_rows(&["aaaa", "abba", "abba", "aaaa"], &[('a', c), ('b', 0xffffff)], (0, 0));
    [tile(gfx, 0x786e64), tile(gfx, 0xdc3c32), tile(gfx, 0x3c5adc), tile(gfx, 0x3cdc5a)]
}

/// A map `w` tiles wide and `h` high of 4-pixel tiles: a solid floor of rock from row
/// `h - 4` down, and above it marks round every chunk border and near the right edge, an
/// animated tile (red then solid green) on each side of the first border.
fn strip(t: &[Sprite; 4], w: u32, h: u32) -> Vec<u32> {
    let mut cells = vec![0u32; (w * h) as usize];
    let floor = h - 4;
    for y in floor..h {
        for x in 0..w {
            cells[(y * w + x) as usize] = encode_cell(Some(t[0]), 0, true);
        }
    }
    let mut mark = |x: u32, y: u32, s: Sprite, solid: bool| cells[(y * w + x) as usize] = encode_cell(Some(s), 0, solid);
    for b in (CHUNK..w).step_by(CHUNK as usize) {
        mark(b - 1, floor - 1, t[2], true);
        mark(b, floor - 1, t[3], false);
        mark(b - 2, floor - 3, t[2], false);
        mark(b + 1, floor - 2, t[3], true);
    }
    mark(CHUNK - 3, floor - 2, t[1], false);
    mark(CHUNK + 2, floor - 2, t[1], false);
    mark(w - 3, floor - 2, t[2], true);
    mark(w - 1, floor - 1, t[3], false);
    cells
}

/// The columns `x0..x1` of a map's cells, as a map of their own.
fn columns(cells: &[u32], w: u32, x0: u32, x1: u32) -> Vec<u32> {
    cells.chunks(w as usize).flat_map(|row| row[x0 as usize..x1 as usize].iter().copied()).collect()
}

fn animate(world: &mut World, index: usize, t: &[Sprite; 4]) {
    let frames = vec![TileFrame { sprite: t[1], ms: 100, solid: false }, TileFrame { sprite: t[3], ms: 100, solid: true }];
    world.animate_tiles(index, &[TileAnimation { tile: t[1], frames }]);
}

#[test]
fn a_chunk_border_draws_lights_and_animates_as_a_small_map_does() {
    let (w, hgt) = (600, 24);
    // The same cells twice: a map 600 wide, across its first two chunk borders, and a
    // map of only the 40 columns round the first border, placed where they lie in the big one.
    let pictures = |small: bool| -> Vec<Image> {
        let mut h = renderer((96, 64));
        h.renderer.settings.lighting = true;
        h.renderer.settings.ambient = Color::linear(0.25, 0.25, 0.25);
        let t = tiles(&mut h.renderer);
        let cells = strip(&t, w, hgt);
        let (x0, x1) = (CHUNK - 20, CHUNK + 20);
        let index = if small {
            let layer = LayerDesc { name: "ground".into(), layer: 10, cells: columns(&cells, w, x0, x1), ..Default::default() };
            h.world.add_tilemap(Vec2::new(x0 as f32 * 4.0, 0.0), (x1 - x0, hgt), (4, 4), vec![layer], vec![])
        } else {
            let layer = LayerDesc { name: "ground".into(), layer: 10, cells, ..Default::default() };
            h.world.add_tilemap(Vec2::ZERO, (w, hgt), (4, 4), vec![layer], vec![])
        };
        animate(&mut h.world, index, &t);
        let border = CHUNK as f32 * 4.0;
        (0..2u64)
            .map(|k| {
                h.renderer.set_time(k * 6, 0.0, 60.0);
                let mut f = h.renderer.begin_frame();
                f.camera(Vec2::new(border + 1.0, 64.0));
                // A light just past the border, whose shadows fall from the marks on both sides.
                f.light(Light::point(Vec2::new(border + 6.0, 60.0), 50.0).shadow(Shadow::Hard).intensity(2.0));
                drop(f);
                h.render();
                h.renderer.read_final()
            })
            .collect()
    };
    let big = pictures(false);
    let small = pictures(true);
    save("chunk_border", &big[0]);
    save("chunk_border_later", &big[1]);
    for k in 0..2 {
        assert!(big[k] == small[k], "the border between two chunks draws as the same cells in one chunk, at time {k}");
    }
    assert!(big[0] != big[1], "the animated tiles change frame");
}

#[test]
fn a_layer_wider_than_the_gpus_largest_texture_loads_and_draws() {
    let mut h = renderer((96, 64));
    let limit = h.renderer.gpu.device.limits().max_texture_dimension_2d;
    let (w, hgt) = (limit + 1000, 24);
    let t = tiles(&mut h.renderer);
    let cells = strip(&t, w, hgt);
    let tail = columns(&cells, w, w - 40, w);
    let index = h.world.add_tilemap(Vec2::ZERO, (w, hgt), (4, 4), vec![LayerDesc { name: "ground".into(), layer: 10, cells, ..Default::default() }], vec![]);
    let end = w as f32 * 4.0;
    let img = shot(&mut h, Vec2::new(end - 48.0, 64.0));
    save("wider_than_a_texture", &img);
    let layer = &h.world.tilemaps[index].layers[0];
    assert_eq!(layer.chunks(), w.div_ceil(CHUNK) as usize, "every chunk holds floor");
    assert_eq!((layer.chunks_drawn(), layer.chunks_uploaded()), (1, 1), "only the last chunk is in view, and only it went to the graphics card");
    assert!(h.world.solid_point(Vec2::new(end - 2.0, 90.0)), "the floor at the far end is solid");

    // The same last 40 columns as a small map draw the same picture.
    let mut k = renderer((96, 64));
    let t2 = tiles(&mut k.renderer);
    assert_eq!(t, t2);
    k.world.add_tilemap(Vec2::new(end - 160.0, 0.0), (40, hgt), (4, 4), vec![LayerDesc { name: "ground".into(), layer: 10, cells: tail, ..Default::default() }], vec![]);
    assert!(shot(&mut k, Vec2::new(end - 48.0, 64.0)) == img);
}

#[test]
fn an_actor_walks_across_a_chunk_border_without_a_seam() {
    #[derive(Clone)]
    struct Walk(ActorId);
    impl Walk {
        fn init(ctx: &mut Ctx) -> Self {
            let t = tiles(ctx.gfx);
            let (w, h) = (600, 24);
            let mut cells = vec![0u32; (w * h) as usize];
            for x in 0..w {
                cells[((h - 4) * w + x) as usize] = encode_cell(Some(t[0]), 0, true);
            }
            ctx.world.add_tilemap(Vec2::ZERO, (w, h), (4, 4), vec![LayerDesc { name: "ground".into(), layer: 10, cells, ..Default::default() }], vec![]);
            let mut a = Actor::at(Vec2::new((CHUNK - 10) as f32 * 4.0, 80.0));
            (a.half_width, a.height, a.gravity) = (3.0, 8.0, 0.3);
            Walk(ctx.actors.spawn(a).unwrap())
        }
    }

    impl Game for Walk {
        fn update(&mut self, ctx: &mut Ctx) {
            ctx.actors.get_mut(self.0).unwrap().vel.x = 1.0;
        }
        fn draw(&self, _: &mut Frame) {}
    }
    let cfg = Config::new("walk").virtual_size(96, 64);
    let mut h = HeadlessGame::new(&cfg, 1, Walk::init).unwrap();
    let id = h.engine.game.0;
    let border = CHUNK as f32 * 4.0;
    let mut crossed = false;
    for tick in 0..120 {
        h.engine.tick();
        let a = h.engine.actors.get(id).unwrap();
        assert!(!a.hit_wall, "tick {tick}: the actor hit something at {}", a.pos);
        assert_eq!(a.pos.y, 80.0, "tick {tick}: the actor stands on the floor at {}", a.pos);
        assert!(a.on_ground || a.vel.y == 0.0);
        crossed |= a.pos.x > border + 20.0;
    }
    assert!(crossed, "the actor walked past the border");
}

#[test]
fn a_map_8192_tiles_on_a_side_draws_only_the_chunks_in_view_and_uploads_only_what_changed() {
    let mut h = renderer((96, 64));
    let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("huge.tmj"), Vec2::ZERO, 10).unwrap();
    let map = &h.world.tilemaps[index];
    assert_eq!((map.start(), map.size), ((-4096, -4096), (8192, 8192)));
    assert_ne!(map.cell(0, -4096, -4096), 0);
    assert_ne!(map.cell(0, 4095, 4095), 0);
    // Tiles in four chunks of the 1,024: the two corners, and two either side of x = 256,
    // which is a chunk border as the map starts 16 chunks before 0.
    assert_eq!(map.layers[0].chunks(), 4);
    assert_eq!(map.layers[0].chunks_uploaded(), 0, "nothing goes to the graphics card before a frame");

    // The camera over the floor at the border: two chunks drawn, and only they uploaded.
    let camera = Vec2::new(256.0 * 4.0, 19.0 * 4.0);
    let img = shot(&mut h, camera);
    save("huge_border", &img);
    let map = &h.world.tilemaps[index];
    assert_eq!((map.layers[0].chunks_drawn(), map.layers[0].chunks_uploaded()), (2, 2));
    assert_eq!(map.last_upload(), 2 * CHUNK * CHUNK);
    // The marks either side of the border are drawn: at (255, 19) and (256, 19).
    let (cx, cy) = (img.0 / 2, img.1 / 2);
    assert_ne!(at(&img, cx - 2, cy + 2), [0, 0, 0]);
    assert_ne!(at(&img, cx + 2, cy + 2), [0, 0, 0]);
    assert_eq!(at(&img, cx - 2, cy - 2), [0, 0, 0]);

    // A cell set next to the border goes up alone, to its own chunk.
    let mark = h.world.tilemaps[index].cell(0, 255, 19);
    h.world.tilemaps[index].set_cell(0, 256, 18, mark);
    shot(&mut h, camera);
    assert_eq!(h.world.tilemaps[index].last_upload(), 1);
    // Two cells far apart in one chunk go up as the rectangle round them, which stays in it.
    h.world.tilemaps[index].set_cell(0, 257, 0, mark);
    h.world.tilemaps[index].set_cell(0, 300, 10, mark);
    shot(&mut h, camera);
    assert_eq!(h.world.tilemaps[index].last_upload(), 44 * 11);
    // A cell in a chunk the graphics card does not hold is not sent until it comes into view.
    h.world.tilemaps[index].set_cell(0, -3000, -3000, mark);
    shot(&mut h, camera);
    let map = &h.world.tilemaps[index];
    assert_eq!((map.last_upload(), map.layers[0].chunks(), map.layers[0].chunks_uploaded()), (0, 5, 2));
    shot(&mut h, Vec2::new(-3000.0 * 4.0, -3000.0 * 4.0));
    let map = &h.world.tilemaps[index];
    assert_eq!((map.last_upload(), map.layers[0].chunks_drawn(), map.layers[0].chunks_uploaded()), (CHUNK * CHUNK, 1, 3));
}

#[test]
fn replacing_or_swapping_a_tilemap_rebuilds_its_gpu_mirror() {
    let mut h = renderer((48, 32));
    let t = tiles(&mut h.renderer);
    let red = vec![encode_cell(Some(t[1]), 0, true); 12 * 8];
    let blue = vec![encode_cell(Some(t[2]), 0, false); 6 * 4];
    let cam = Vec2::new(24.0, 16.0);

    let idx = h.world.add_tilemap(Vec2::ZERO, (12, 8), (4, 4), vec![LayerDesc { name: "ground".into(), layer: 10, cells: red, ..Default::default() }], vec![]);
    let first_img = shot(&mut h, cam);
    assert_eq!(h.world.tilemaps[idx].last_upload(), 12 * 8);
    assert!(at(&first_img, 0, 0)[0] > 150 && at(&first_img, 0, 0)[2] < 80, "first map draws red");
    assert!(at(&first_img, 32, 20)[0] > 150, "first map covers (32, 20)");

    // Replacing in place keeps the slot's index and rebuilds the GPU mirror with new size and animation.
    h.world.replace_tilemap(idx, Vec2::ZERO, (6, 4), (4, 4), vec![LayerDesc { name: "ground".into(), layer: 10, cells: blue, ..Default::default() }], vec![]);
    animate(&mut h.world, idx, &t);
    let second_img = shot(&mut h, cam);
    assert_eq!(h.world.tilemaps[idx].last_upload(), 6 * 4);
    assert!(at(&second_img, 0, 0)[2] > 150 && at(&second_img, 0, 0)[0] < 80, "replaced map draws blue");
    assert_eq!(at(&second_img, 32, 20), [0, 0, 0], "smaller replaced map no longer covers (32, 20)");
    assert_eq!(h.world.tilemaps[idx].layers[0].chunks_uploaded(), 1);

    // Direct swap on `world.tilemaps` with a CPU-built `Tilemap` rebuilds the GPU mirror too.
    let green = vec![encode_cell(Some(t[3]), 0, true); 12 * 8];
    let cpu_map = Tilemap::new(Vec2::ZERO, (12, 8), (4, 4), vec![LayerDesc { name: "ground".into(), layer: 10, cells: green, ..Default::default() }], vec![]);
    let saved = std::mem::replace(&mut h.world.tilemaps[idx], cpu_map);
    let green_img = shot(&mut h, cam);
    assert!(at(&green_img, 0, 0)[1] > 150, "CPU-constructed tilemap draws green");

    // Swapping the previous map back re-uploads and renders identically.
    h.world.tilemaps[idx] = saved;
    let restored_img = shot(&mut h, cam);
    assert_eq!(restored_img, second_img, "swapped-back tilemap renders identically");
}
