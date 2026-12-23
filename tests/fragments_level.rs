//! Fragments in a level (SPEC.md sections 8.8, 13.1 and 15.2): terrain a level made from a Tiled
//! terrain layer takes Fragment detection like any other, a Fragment in flight goes with the
//! level, and a World Save taken in flight plays on in a fresh engine. These need a GPU adapter
//! (a software one is fine).

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::world::terrain::FragmentSettings;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const COLS: u32 = 12;
const ROWS: u32 = 12;
const PLAIN: u32 = 3;
const CUT: Vec2 = Vec2::new(44.0, 64.0);

/// A game that turns Fragment detection on for the terrain of every level it enters.
#[derive(Clone)]
struct Quarry;

impl Quarry {
    fn init(_: &mut Ctx) -> Self {
        Quarry
    }
}

impl Game for Quarry {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
    fn level_entered(&mut self, ctx: &mut Ctx) {
        if let Some(terrain) = ctx.world.terrain.as_mut() {
            terrain.set_fragments(Some(FragmentSettings::default()));
        }
    }
}

fn game() -> HeadlessGame<Quarry> {
    let mut cfg = Config::new("fragments_level");
    cfg.gfx = GfxConfig {
        virtual_size: (96, 64),
        guard: 8,
        max_sprites: 64,
        max_particles: 64,
        ..Default::default()
    };
    HeadlessGame::new(&cfg, 1, Quarry::init).unwrap()
}

/// A map of 12 by 12 cells of 8 pixels whose one terrain layer holds a floor of two rows, a stem
/// one cell wide on it and a slab of five by two cells on the stem. One more cell in a corner
/// keeps the terrain's box tall enough that the slab does not touch its top edge, which would hold it.
fn quarry_map() -> PathBuf {
    static MAP: OnceLock<PathBuf> = OnceLock::new();
    MAP.get_or_init(write_quarry_map).clone()
}

fn write_quarry_map() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fragments_level");
    std::fs::create_dir_all(&dir).unwrap();
    let tsx = std::fs::canonicalize("tests/assets/tiled/terrain/mats.tsx").unwrap();
    let mut data = vec![0u32; (COLS * ROWS) as usize];
    let mut put = |col: u32, row: u32| data[(row * COLS + col) as usize] = PLAIN;
    (0..COLS).for_each(|col| (10..12).for_each(|row| put(col, row)));
    (6..10).for_each(|row| put(5, row));
    put(11, 0);
    (3..8).for_each(|col| (4..6).for_each(|row| put(col, row)));
    let cells = data.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let map = format!(
        r#"{{"type":"map","version":"1.10","orientation":"orthogonal","renderorder":"right-down","infinite":false,"width":{COLS},"height":{ROWS},"tilewidth":8,"tileheight":8,"nextlayerid":2,"nextobjectid":1,"tilesets":[{{"firstgid":1,"source":"{}"}}],"layers":[{{"id":1,"name":"rock","type":"tilelayer","width":{COLS},"height":{ROWS},"x":0,"y":0,"visible":true,"opacity":1,"data":[{cells}],"properties":[{{"name":"terrain","type":"bool","value":true}}]}}]}}"#,
        tsx.display()
    );
    let path = dir.join("quarry.tmj");
    std::fs::write(&path, map).unwrap();
    path
}

fn terrain(h: &HeadlessGame<Quarry>) -> &Terrain {
    h.engine.world.terrain.as_ref().expect("the level made a terrain")
}

fn in_flight(h: &HeadlessGame<Quarry>) -> usize {
    h.engine.world.solids.iter().filter(|(_, s)| s.fragment).count()
}

/// Every pixel of the terrain with its material.
fn picture(h: &HeadlessGame<Quarry>) -> Vec<(Option<[u8; 4]>, Option<Material>)> {
    let t = terrain(h);
    let (w, hh) = t.size();
    (0..hh as i32)
        .flat_map(|y| (0..w as i32).map(move |x| (x, y)))
        .map(|(x, y)| (t.pixel(x, y), t.material_at(x, y)))
        .collect()
}

fn solid_pixels(h: &HeadlessGame<Quarry>) -> usize {
    let t = terrain(h);
    let (w, hh) = t.size();
    (0..hh as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).filter(|&(x, y)| t.solid_at(x, y)).count()
}

/// The first solid pixel down column `x`.
fn top_of(h: &HeadlessGame<Quarry>, x: i32) -> Option<i32> {
    let t = terrain(h);
    (0..t.size().1 as i32).find(|&y| t.solid_at(x, y))
}

fn entered() -> HeadlessGame<Quarry> {
    let mut h = game();
    h.engine.enter_level(quarry_map(), "").unwrap_or_else(|e| panic!("{e}"));
    h.step();
    h
}

/// Cuts the stem and steps until a Fragment is in the air.
fn cut_and_wait_for_the_piece(h: &mut HeadlessGame<Quarry>) {
    h.engine.world.terrain.as_mut().unwrap().carve_circle(CUT, 5.0, |_| {});
    for _ in 0..3 {
        h.step();
        if in_flight(h) > 0 {
            return;
        }
    }
    panic!("no Fragment was made");
}

#[test]
fn terrain_made_from_a_tiled_layer_drops_its_cut_free_piece_when_the_game_turned_detection_on() {
    let mut h = entered();
    assert!(terrain(&h).fragments().is_some(), "the game turned detection on in level_entered");
    let (slab_top, rest) = (top_of(&h, 28).unwrap(), solid_pixels(&h));
    let mut removed = 0;
    h.engine.world.terrain.as_mut().unwrap().carve_circle(CUT, 5.0, |_| removed += 1);
    assert!(removed > 0);
    let mut ticks = 0;
    while ticks < 600 && (ticks == 0 || in_flight(&h) > 0 || terrain(&h).fragment_pixels_searched() > 0) {
        h.step();
        ticks += 1;
    }
    assert!(ticks < 600, "the piece landed");
    assert!(h.engine.world.solids.is_empty(), "nothing is left in the air");
    assert!(top_of(&h, 28).unwrap() > slab_top, "the slab came down: its top was at {slab_top} and is at {:?}", top_of(&h, 28));
    assert_eq!(solid_pixels(&h), rest - removed as usize, "the piece is terrain again, pixel for pixel");
}

#[test]
fn leaving_a_level_with_a_fragment_in_flight_removes_it_and_stamps_nothing_into_the_next_level() {
    let mut h = entered();
    cut_and_wait_for_the_piece(&mut h);
    assert_eq!(in_flight(&h), 1);

    h.engine.enter_level("tests/assets/tiled/terrain/ground.tmj", "").unwrap();
    h.step();
    assert!(h.engine.world.solids.is_empty(), "the Fragment went with the level");
    let mut fresh = game();
    fresh.engine.enter_level("tests/assets/tiled/terrain/ground.tmj", "").unwrap();
    fresh.step();
    assert!(picture(&h) == picture(&fresh), "the next level's terrain is what it is when the game starts in it");
    for _ in 0..120 {
        h.step();
        fresh.step();
    }
    assert!(h.engine.world.solids.is_empty());
    assert!(picture(&h) == picture(&fresh), "nothing of the piece landed in it later");
}

#[test]
fn a_world_save_taken_with_a_fragment_in_flight_in_a_level_plays_on_in_a_fresh_engine_as_the_original_does() {
    let mut was = entered();
    cut_and_wait_for_the_piece(&mut was);
    was.step();
    assert_eq!(in_flight(&was), 1, "the piece is still in the air when the save is taken");
    let save = was.engine.save_world().unwrap();

    let mut fresh = game();
    fresh.engine.load_world(&save).unwrap();
    assert_eq!(in_flight(&fresh), 1);
    assert_eq!(fresh.engine.state_hash(), was.engine.state_hash(), "the same state hash as the saved world");
    assert!(fresh.engine.world.level().is_some(), "the save's level is entered again");

    let mut landed = false;
    for tick in 0..600 {
        was.step();
        fresh.step();
        assert_eq!(fresh.engine.state_hash(), was.engine.state_hash(), "the state hashes part at tick {tick} after the load");
        landed |= in_flight(&was) == 0;
        if landed && tick > 40 {
            break;
        }
    }
    assert!(landed, "the piece landed");
    assert_eq!(in_flight(&fresh), 0);
    assert!(picture(&fresh) == picture(&was), "the piece landed where it did in the original");
}
