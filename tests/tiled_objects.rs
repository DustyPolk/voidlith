//! Tile objects, drawn by the engine as Tiled draws them, y-sorted object layers and collision
//! from Tiled's collision editor (SPEC.md section 8.8). The maps and Tiled's
//! own pictures of them, from `tmxrasterizer`, are made by
//! `tests/assets/tiled/objects/make.mjs`.

use voidlith::assets::decode_png;
use voidlith::world::tilemap::MapObject;
use voidlith::headless::{Headless, HeadlessGame, save_png};
use voidlith::prelude::*;
use voidlith::tiled::load_tiled;
use std::path::Path;

const DIR: &str = "tests/assets/tiled/objects";

type Image = (u32, u32, Vec<u8>);

/// A renderer whose final image shows a tile's colours as they are: no light but a white
/// ambient, a black sky, no palette.
fn renderer(view: (u32, u32)) -> Headless {
    let mut h = Headless::new(GfxConfig { virtual_size: view, guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() }, 1).unwrap();
    h.renderer.settings = Settings::pixel_art();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.settings.ambient = Color::WHITE;
    h
}

/// The final image with its top-left corner at world point `at`, at `ms` of game time, with
/// what `draw` records.
fn shot(h: &mut Headless, at: Vec2, ms: u64, draw: impl FnOnce(&mut Frame)) -> Image {
    let (w, hgt) = h.renderer.cfg.virtual_size;
    let size = Vec2::new(w as f32, hgt as f32);
    h.renderer.set_time(ms * 60 / 1000, 0.0, 60.0);
    let mut f = h.renderer.begin_frame();
    f.camera(at + size * 0.5);
    draw(&mut f);
    h.render();
    h.renderer.read_final()
}

fn load_png(path: &str) -> Image {
    decode_png(Path::new(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn px(img: &Image, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

/// Saves an image, and a copy 8 times as large, under `target/shots/73b3`.
fn save(name: &str, img: &Image) {
    std::fs::create_dir_all("target/shots/73b3").unwrap();
    save_png(format!("target/shots/73b3/{name}.png"), img.0, img.1, &img.2).unwrap();
    let big: Vec<u8> = (0..img.1 * 8).flat_map(|y| (0..img.0 * 8).flat_map(move |x| img.2[(((y / 8) * img.0 + x / 8) * 4) as usize..][..4].to_vec())).collect();
    save_png(format!("target/shots/73b3/{name}_x8.png"), img.0 * 8, img.1 * 8, &big).unwrap();
}

/// Compares the engine's picture with Tiled's: every pixel Tiled leaves clear is the
/// engine's black sky, and every other has Tiled's colour. Panics with the pixels that
/// differ.
fn matches_tiled(name: &str, ours: &Image, tiled: &Image) {
    save(name, ours);
    let mut want = vec![0u8; ours.2.len()];
    let mut wrong = Vec::new();
    for y in 0..ours.1 {
        for x in 0..ours.0 {
            let t = &tiled.2[((y * tiled.0 + x) * 4) as usize..][..4];
            let w = if t[3] == 0 { [0, 0, 0] } else { [t[0], t[1], t[2]] };
            let i = ((y * ours.0 + x) * 4) as usize;
            want[i..i + 4].copy_from_slice(&[w[0], w[1], w[2], 255]);
            if ours.2[i..i + 3] != w {
                wrong.push((x, y, [ours.2[i], ours.2[i + 1], ours.2[i + 2]], w));
            }
        }
    }
    save(&format!("{name}_tiled"), &(ours.0, ours.1, want));
    assert!(wrong.is_empty(), "{name}: {} pixels differ from Tiled's picture, the first (x, y, ours, Tiled's): {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
}

fn object<'a>(objects: &'a [MapObject], name: &str) -> &'a MapObject {
    objects.iter().find(|o| o.name == name).unwrap_or_else(|| panic!("no object '{name}'"))
}

#[test]
fn tile_objects_match_tiled() {
    let tiled = load_png(&format!("{DIR}/objects.png"));
    let mut h = renderer((tiled.0, tiled.1));
    let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("objects.tmx"), Vec2::ZERO, 10).unwrap();
    // Plain, mirrored, turned by each quarter, stretched, shrunk, overlapping (by their
    // bottom edge on one layer, in file order on the other) and hidden.
    let img = shot(&mut h, Vec2::ZERO, 0, |_| {});
    matches_tiled("objects", &img, &tiled);
    // After 600 ms the pines show their second frame, the autumn oak.
    let img = shot(&mut h, Vec2::ZERO, 600, |_| {});
    matches_tiled("objects_600", &img, &load_png(&format!("{DIR}/objects_600.png")));

    let objects = &h.world.tilemaps[index].objects;
    let (oak, quarter, hidden, first) = (object(objects, "oak"), object(objects, "quarter"), object(objects, "hidden"), object(objects, "first"));
    // The ground is layer 10; each object layer takes the next, in file order.
    assert_eq!((oak.layer, first.layer), (11, 12));
    assert_eq!((oak.pos, oak.size, oak.rotation, oak.drawn), (Vec2::new(8.0, 16.0), Vec2::new(8.0, 16.0), 0.0, true));
    assert_eq!((quarter.pos, quarter.rotation), (Vec2::new(56.0, 24.0), 90.0));
    assert!(!hidden.drawn, "an object Tiled hides is not drawn");
    // Nothing in this map collides.
    assert!(h.world.tilemaps[index].object_solids().is_empty());
}

#[test]
fn the_same_map_saved_by_tiled_as_json_draws_the_same() {
    let tmj = Path::new(DIR).join("objects.tmj");
    let tiled = load_png(&format!("{DIR}/objects.png"));
    let mut h = renderer((tiled.0, tiled.1));
    load_tiled(&mut h.renderer, &mut h.world, &tmj, Vec2::ZERO, 10).unwrap();
    let img = shot(&mut h, Vec2::ZERO, 0, |_| {});
    matches_tiled("objects_tmj", &img, &tiled);
}

#[test]
fn an_actor_on_a_y_sorted_object_layer_is_behind_a_pillar_above_its_base_and_in_front_below() {
    let mut h = renderer((96, 64));
    let index = load_tiled(&mut h.renderer, &mut h.world, Path::new(DIR).join("pillars.tmx"), Vec2::ZERO, 10).unwrap();
    let map = &h.world.tilemaps[index];
    let (pillar, marker) = (object(&map.objects, "pillar").clone(), object(&map.objects, "left to the game").clone());
    assert_eq!((pillar.pos, pillar.layer), (Vec2::new(40.0, 32.0), 11));
    assert!(!marker.drawn, "an object layer with draw false is left to the game");
    let actor = h.renderer.sprite_from_rows(&["mmmmmmmm"; 8], &[('m', 0xff00ff)], (0, 0));
    let magenta = [255, 0, 255];
    let stone = px(&load_png(&format!("{DIR}/props.png")), 3, 8);

    // The actor's feet at row 40, above the pillar's base at row 48: behind it.
    let img = shot(&mut h, Vec2::ZERO, 0, |f| {
        f.sprite(actor, Vec2::new(40.0, 32.0)).layer(pillar.layer);
    });
    save("behind", &img);
    assert_eq!(px(&img, 43, 36), stone, "the pillar hides the actor whose feet are above its base");
    assert_eq!(px(&img, 47, 36), magenta, "the actor shows where the pillar's picture is clear");

    // The actor's feet at row 52, below the pillar's base: in front of it.
    let img = shot(&mut h, Vec2::ZERO, 0, |f| {
        f.sprite(actor, Vec2::new(40.0, 44.0)).layer(pillar.layer);
    });
    save("in_front", &img);
    assert_eq!(px(&img, 43, 46), magenta, "the actor whose feet are below the base is in front of the pillar");

    // The object layer left to the game draws nothing: the ground shows where its oak is.
    let ground = px(&img, 4, 44);
    assert_ne!(ground, [0, 0, 0]);
    assert_ne!(px(&img, 11, 36), [40, 160, 70], "the marker's oak is not drawn");
}

/// The map the walking test loads: pillars.tmx, or Tiled's JSON of it, whose tileset of
/// pillars is JSON too.
static PILLARS: std::sync::Mutex<&str> = std::sync::Mutex::new("pillars.tmx");

#[test]
fn a_pillar_blocks_an_actor_at_its_base_and_not_at_its_top() {
    for file in ["pillars.tmx", "pillars.tmj"] {
        *PILLARS.lock().unwrap() = file;
        walk_past_the_pillar(file);
    }
}

fn walk_past_the_pillar(file: &str) {
    #[derive(Clone)]
    struct Walk([ActorId; 2]);
    impl Walk {
        fn init(ctx: &mut Ctx) -> Self {
            let file = *PILLARS.lock().unwrap();
            load_tiled(ctx.gfx, &mut ctx.sim.world, Path::new(DIR).join(file), Vec2::ZERO, 10).unwrap();
            // Seen from above: no gravity, feet at row 40 (beside the pillar's top) and at
            // row 47 (beside its base).
            let spawn = |ctx: &mut Ctx, y: f32| {
                let mut a = Actor::at(Vec2::new(20.0, y));
                (a.half_width, a.height, a.gravity) = (3.0, 4.0, 0.0);
                ctx.actors.spawn(a).unwrap()
            };
            Walk([spawn(ctx, 40.0), spawn(ctx, 47.0)])
        }
    }

    impl Game for Walk {
        fn update(&mut self, ctx: &mut Ctx) {
            for id in self.0 {
                ctx.actors.get_mut(id).unwrap().vel = Vec2::new(1.0, 0.0);
            }
        }
        fn draw(&self, _: &mut Frame) {}
    }
    let cfg = Config::new("pillars").virtual_size(96, 64);
    let mut h = HeadlessGame::new(&cfg, 1, Walk::init).unwrap();
    let solids = h.engine.world.tilemaps[0].object_solids().to_vec();
    // The pillar's shape is its bottom four rows; the crate, solid with no shapes, is its
    // whole picture.
    assert_eq!(solids, vec![(Vec2::new(40.0, 44.0), Vec2::new(48.0, 48.0)), (Vec2::new(64.0, 32.0), Vec2::new(72.0, 48.0))], "{file}");
    for _ in 0..80 {
        h.engine.tick();
    }
    let [top, base] = h.engine.game.0.map(|id| h.engine.actors.get(id).unwrap().pos);
    assert_eq!(base.x, 37.0, "{file}: the actor beside the pillar's base stops at it");
    assert_eq!(top.x, 61.0, "{file}: the actor beside the pillar's top walks past it, and stops at the crate");
}
