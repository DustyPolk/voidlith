use voidlith::assets::load_aseprite;
use voidlith::headless::{Headless, skip_without_gpu};
use voidlith::prelude::*;
use voidlith::script::Scripts;
use voidlith_sim::files::{self, Pack};
use voidlith::tiled::load_tiled;

/// This file holds one test because a pack can be mounted once per process.
#[test]
fn a_sheet_a_map_and_a_sound_load_from_an_embedded_pack() {
    if skip_without_gpu() {
        return;
    }
    let mut pack = Pack::new();
    for (from, to) in [
        ("assets/player.aseprite", "embedded/player.aseprite"),
        ("assets/level.tmj", "embedded/maps/level.tmj"),
        ("assets/tiles.tsj", "embedded/maps/tiles.tsj"),
        ("assets/tiles.png", "embedded/maps/tiles.png"),
        ("assets/tiled/templates/crystal_hum.wav", "embedded/sfx/hum.wav"),
        ("assets/scripts/bat.luau", "embedded/scripts/bat.luau"),
    ] {
        pack.insert(to, std::fs::read(from).unwrap());
    }
    assert!(!std::path::Path::new("embedded").exists(), "the packed files must not be on the disk");
    let bytes: &'static [u8] = Box::leak(pack.to_bytes().unwrap().into_boxed_slice());
    files::mount(Pack::from_static(bytes).unwrap()).unwrap();

    let mut h = Headless::new(GfxConfig { virtual_size: (64, 64), guard: 0, ..Default::default() }, 1).unwrap();
    let sheet = load_aseprite(&mut h.renderer, "embedded/player.aseprite", Pivot::TopLeft).unwrap();
    assert!(!sheet.frames.is_empty());

    let map = load_tiled(&mut h.renderer, &mut h.world, "embedded/maps/level.tmj", Vec2::ZERO, 0).unwrap();
    assert!(h.world.tilemaps[map].is_loaded(), "the map's tileset and image came from the pack beside it");

    let sound = Sound::load("embedded/sfx/hum.wav").unwrap();
    assert!(sound.seconds() > 0.0);

    let mut scripts = Scripts::new(16).unwrap();
    scripts.load_file("bat", "embedded/scripts/bat.luau").unwrap();
    assert_eq!(files::read("embedded/missing.png").unwrap_err().kind(), std::io::ErrorKind::NotFound);
}
