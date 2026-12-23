//! PNG sprite sheets with an Aseprite JSON sidecar beside them (SPEC.md section 17.1). Each sheet under `tests/assets/sheets/` is an `.aseprite` fixture of
//! `tests/assets/` exported by Aseprite's own exporter (`sheets/make.lua`), so the sheet the
//! sidecar gives must be the sheet the `.aseprite` file gives:
//! - `directions_array`: `directions.aseprite` as an untrimmed strip, array layout;
//!   `directions_hash` packed with padding, hash layout.
//! - `slices_trimmed`: `slices.aseprite` trimmed and packed (every frame shares one
//!   rectangle), array layout; `slices_hash` untrimmed in rows, hash layout.
//! - `data_layers`: `data_layers.aseprite`'s colour as an untrimmed strip, with each data
//!   layer exported alone as its side file (`_n`, `_e`, `_o`); `data_layers_trimmed` trimmed
//!   to the block at (4, 4), without side files.
//! - `walk_cycle_sheet`: pixl's own sidecar fixture (`meta.app` "Pixl").
//!
//! Tests work on copies in a scratch folder. Those that load into the atlas need a GPU
//! adapter (a software one is fine).

#![cfg(feature = "aseprite")]

use voidlith::assets::{Decoded, LoadOpts, Pivot, decode_aseprite_with, decode_sheet_with};
use std::path::{Path, PathBuf};

const SHEETS: &str = "tests/assets/sheets";

/// A fresh directory under the test build directory.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sidecar_sheets").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Copies the named fixture files into a fresh scratch folder and returns it.
fn copies(name: &str, files: &[&str]) -> PathBuf {
    let dir = scratch(name);
    for f in files {
        std::fs::copy(Path::new(SHEETS).join(f), dir.join(f)).unwrap();
    }
    dir
}

fn decode(path: &Path, opts: LoadOpts) -> Decoded {
    decode_sheet_with(path, opts).unwrap_or_else(|e| panic!("{}: {e}", path.display())).decoded
}

/// Asserts two decoded sheets show the same frames, timing, tags, slices and panels.
/// Frame events are not compared: Aseprite's JSON has no cel text.
fn assert_same(got: &Decoded, want: &Decoded, lighting: bool) {
    assert_eq!(got.frame_count, want.frame_count, "frame count");
    assert_eq!(got.images.len(), want.images.len(), "frames and panel pieces");
    for (i, (g, w)) in got.images.iter().zip(&want.images).enumerate() {
        assert_eq!((g.w, g.h, g.pivot), (w.w, w.h, w.pivot), "image {i}: size and pivot");
        assert!(g.rgba == w.rgba, "image {i}: pixels");
        if lighting {
            assert!(g.aux == w.aux, "image {i}: lighting");
        }
    }
    assert_eq!(got.durations_ms, want.durations_ms, "durations");
    assert_eq!(format!("{:?}", got.tags), format!("{:?}", want.tags), "tags");
    assert_eq!(got.size, want.size, "size");
    assert_eq!(got.slices, want.slices, "slices");
    assert_eq!(got.panels, want.panels, "panels");
}

#[test]
fn an_untrimmed_array_export_decodes_as_its_aseprite_file() {
    let dir = copies("array", &["directions_array.png", "directions_array.json"]);
    let opts = LoadOpts::new(Pivot::BottomCenter);
    let got = decode(&dir.join("directions_array.png"), opts);
    let want = decode_aseprite_with(Path::new("tests/assets/directions.aseprite"), opts).unwrap();
    assert_same(&got, &want, true);
    assert!(got.events.is_empty(), "cel text is not in a sidecar");
}

#[test]
fn a_packed_hash_export_decodes_as_its_aseprite_file() {
    let dir = copies("hash", &["directions_hash.png", "directions_hash.json"]);
    let opts = LoadOpts::new(Pivot::Center);
    let got = decode(&dir.join("directions_hash.png"), opts);
    let want = decode_aseprite_with(Path::new("tests/assets/directions.aseprite"), opts).unwrap();
    assert_same(&got, &want, true);
}

#[test]
fn trimmed_frames_slices_and_panels_decode_as_their_aseprite_file() {
    let want = decode_aseprite_with(Path::new("tests/assets/slices.aseprite"), LoadOpts::new(Pivot::BottomCenter)).unwrap();
    assert_eq!(want.panels.len(), 1, "the fixture has its nine-slice panel");
    for name in ["slices_trimmed", "slices_hash"] {
        let dir = copies(name, &[&format!("{name}.png"), &format!("{name}.json")]);
        let got = decode(&dir.join(format!("{name}.png")), LoadOpts::new(Pivot::BottomCenter));
        assert_same(&got, &want, true);
    }
}

#[test]
fn side_files_light_each_frame_and_the_pivot_slice_places_it() {
    let files = ["data_layers.png", "data_layers.json", "data_layers_n.png", "data_layers_e.png", "data_layers_o.png"];
    let dir = copies("lit", &files);
    let opts = LoadOpts::new(Pivot::TopLeft);
    let want = decode_aseprite_with(Path::new("tests/assets/data_layers.aseprite"), opts).unwrap();
    assert!(want.images[0].aux.is_some(), "the fixture's first frame is lit");
    let got = decode(&dir.join("data_layers.png"), opts);
    assert_same(&got, &want, true);

    // Trimmed to the block at (4, 4): the frames land where the untrimmed ones do.
    let dir = copies("lit_trimmed", &["data_layers_trimmed.png", "data_layers_trimmed.json"]);
    let got = decode(&dir.join("data_layers_trimmed.png"), opts);
    assert_same(&got, &want, false);
}

#[test]
fn each_sheet_says_what_it_came_from() {
    use voidlith::assets::SheetOrigin;
    let dir = copies("provenance", &["directions_array.png", "directions_array.json", "walk_cycle_sheet.png", "walk_cycle_sheet.json"]);
    let from = |p: &Path| decode_sheet_with(p, LoadOpts::default()).unwrap().origin;
    assert_eq!(from(Path::new("tests/assets/directions.aseprite")), SheetOrigin::Aseprite);
    assert_eq!(
        from(&dir.join("directions_array.png")),
        SheetOrigin::Sidecar {
            app: "http://www.aseprite.org/".to_string()
        }
    );
    assert_eq!(from(&dir.join("walk_cycle_sheet.png")), SheetOrigin::Sidecar { app: "Pixl".to_string() });
}

#[test]
fn a_frame_packed_rotated_is_refused_and_says_so() {
    let dir = copies("rotated", &["directions_array.png", "directions_array.json"]);
    let json = dir.join("directions_array.json");
    let text = std::fs::read_to_string(&json).unwrap();
    std::fs::write(&json, text.replacen("\"rotated\": false", "\"rotated\": true", 1)).unwrap();
    let e = decode_sheet_with(&dir.join("directions_array.png"), LoadOpts::default()).err().expect("refused");
    assert!(e.contains("rotated") && e.contains("frame 0") && e.contains("directions_array.json"), "{e}");
}

#[test]
fn json_beside_the_png_that_is_not_its_sidecar_is_ignored() {
    use voidlith::assets::SheetOrigin;
    let dir = copies("ignored", &["walk_cycle_sheet.png"]);
    let png = dir.join("walk_cycle_sheet.png");
    let json = dir.join("walk_cycle_sheet.json");
    let sidecar_for_another_png = std::fs::read_to_string(Path::new(SHEETS).join("walk_cycle_sheet.json"))
        .unwrap()
        .replace("walk_cycle_sheet.png", "other.png");
    let others = [
        // A Tiled map, and a PixelLab tileset's metadata, named like the PNG.
        std::fs::read_to_string("tests/assets/tiled/map_csv.tmj").unwrap(),
        std::fs::read_to_string("assets/hourglass/src/raw/ts_caverns.json").unwrap(),
        sidecar_for_another_png,
    ];
    for text in others {
        std::fs::write(&json, &text).unwrap();
        let got = decode_sheet_with(&png, LoadOpts::new(Pivot::TopLeft)).unwrap();
        assert_eq!(got.origin, SheetOrigin::Image);
        let d = got.decoded;
        assert_eq!((d.frame_count, d.size, d.tags.len()), (1, (32, 16), 0), "the PNG is one frame");
        // Trimmed to both blocks, (2, 2) to (30, 14).
        assert_eq!((d.images[0].w, d.images[0].h, d.images[0].pivot), (28, 12, (-2, -2)));
    }
}

// ---- Through the asset store, into the atlas ---------------------------------------------

use voidlith::assets::{Assets, SheetOrigin, SpriteSheet};
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;

fn headless() -> Headless {
    Headless::new(
        GfxConfig {
            virtual_size: (32, 32),
            guard: 0,
            max_sprites: 128,
            max_particles: 16,
            ..Default::default()
        },
        1,
    )
    .unwrap()
}

/// The frame shown first, then after each of `ticks` ticks of 100 ms, with the events each tick reported.
fn play(sheet: &SpriteSheet, tag: &str, ticks: usize) -> Vec<(u16, Vec<String>)> {
    let mut anim = sheet.tag(tag);
    let mut seen = vec![(anim.frame, Vec::new())];
    for _ in 0..ticks {
        anim.tick(sheet, 100.0);
        seen.push((anim.frame, anim.events(sheet).map(str::to_string).collect()));
    }
    seen
}

/// Makes sure a file just written counts as changed even when the clock did not move.
fn touch(path: &Path, seconds_ahead: u64) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds_ahead);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

#[test]
fn a_sidecar_sheet_plays_every_tag_as_its_aseprite_file_does() {
    let dir = copies("play", &["directions_array.png", "directions_array.json"]);
    let mut h = headless();
    let mut assets = Assets::default();
    let png = assets.load_sheet(&mut h.renderer, "png", dir.join("directions_array.png"), Pivot::TopLeft).unwrap();
    let ase = assets.load_sheet(&mut h.renderer, "ase", "tests/assets/directions.aseprite", Pivot::TopLeft).unwrap();
    assert_eq!(
        assets.sheet_origin(png),
        Some(&SheetOrigin::Sidecar {
            app: "http://www.aseprite.org/".to_string()
        })
    );
    assert_eq!(assets.sheet_origin(ase), Some(&SheetOrigin::Aseprite));
    let (png, ase) = (assets.sheet(png), assets.sheet(ase));
    assert_eq!(png.tags.len(), 6);
    let frames = |s: &SpriteSheet, tag| play(s, tag, 9).into_iter().map(|(f, _)| f).collect::<Vec<_>>();
    for tag in &ase.tags {
        assert_eq!(frames(png, &tag.name), frames(ase, &tag.name), "tag {}", tag.name);
    }
    // The tag event of `once` (frames 4 and 5, which have no cel text) is reported as from the file.
    let once = play(png, "once", 3);
    assert_eq!(once, play(ase, "once", 3));
    assert!(once.iter().any(|(_, e)| e.iter().any(|e| e == "swing")), "{once:?}");
}

#[test]
fn a_sheet_exported_by_pixl_loads_and_plays_its_tag() {
    let dir = copies("pixl", &["walk_cycle_sheet.png", "walk_cycle_sheet.json"]);
    let mut h = headless();
    let mut assets = Assets::default();
    let id = assets.load_sheet(&mut h.renderer, "walk", dir.join("walk_cycle_sheet.png"), Pivot::BottomCenter).unwrap();
    assert_eq!(assets.sheet_origin(id), Some(&SheetOrigin::Sidecar { app: "Pixl".to_string() }));
    let sheet = assets.sheet(id);
    assert_eq!((sheet.size, sheet.durations_ms.clone()), ((16, 16), vec![100, 100]));
    let walk = play(sheet, "walk", 3).into_iter().map(|(f, _)| f).collect::<Vec<_>>();
    assert_eq!(walk, [0, 1, 0, 1]);
    // Each frame is its own 12 x 12 block, trimmed.
    assert_eq!(h.renderer.atlas.size(sheet.frames[0]), (12, 12));
    assert_eq!(h.renderer.atlas.size(sheet.frames[1]), (12, 12));
}

#[test]
fn saving_the_sidecar_or_the_png_reloads_the_sheet() {
    let dir = copies("reload", &["walk_cycle_sheet.png"]);
    let (png, json) = (dir.join("walk_cycle_sheet.png"), dir.join("walk_cycle_sheet.json"));
    let mut h = headless();
    let mut assets = Assets::default();
    let id = assets.load_sheet(&mut h.renderer, "walk", &png, Pivot::TopLeft).unwrap();
    assert_eq!((assets.sheet(id).frames.len(), assets.sheet_origin(id)), (1, Some(&SheetOrigin::Image)), "no sidecar yet: one frame");
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0, "nothing changed yet");

    // A sidecar saved beside it later is picked up.
    std::fs::copy(Path::new(SHEETS).join("walk_cycle_sheet.json"), &json).unwrap();
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(assets.sheet(id).frames.len(), 2);
    assert_eq!(assets.sheet_origin(id), Some(&SheetOrigin::Sidecar { app: "Pixl".to_string() }));
    let frames = assets.sheet(id).frames.clone();

    // Saving the sidecar: new durations and a renamed tag.
    let text = std::fs::read_to_string(&json).unwrap().replace("\"duration\": 100", "\"duration\": 250").replace("\"walk\"", "\"run\"");
    std::fs::write(&json, text).unwrap();
    touch(&json, 2);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    let sheet = assets.sheet(id);
    assert_eq!((sheet.durations_ms.clone(), sheet.tags[0].name.as_str()), (vec![250, 250], "run"));
    assert_eq!(sheet.frames, frames, "sprite ids are stable across a reload");

    // Saving the PNG: frame 0 a 4 x 4 block, frame 1 empty.
    let mut rgba = vec![0u8; 32 * 16 * 4];
    for y in 0..4 {
        for x in 0..4 {
            rgba[(y * 32 + x) * 4..][..4].copy_from_slice(&[255, 255, 255, 255]);
        }
    }
    save_png(&png, 32, 16, &rgba).unwrap();
    touch(&png, 4);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    let sheet = assets.sheet(id);
    assert_eq!(sheet.frames, frames);
    assert_eq!((h.renderer.atlas.size(frames[0]), h.renderer.atlas.size(frames[1])), ((4, 4), (1, 1)));

    // A sidecar the engine cannot use (a tag past the last frame) keeps the last good sheet
    // and says why. One that is not JSON at all is not a sidecar: see the test below.
    let text = std::fs::read_to_string(&json).unwrap().replace("\"to\": 1", "\"to\": 9");
    std::fs::write(&json, text).unwrap();
    touch(&json, 6);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0);
    let errors = assets.take_errors();
    assert!(
        errors.len() == 1 && errors[0].contains("walk_cycle_sheet.json") && errors[0].contains("keeping the old version"),
        "{errors:?}"
    );
    assert_eq!(assets.sheet(id).durations_ms, vec![250, 250]);
}

/// A game holding one sidecar sheet, to check that the engine itself polls its files.
#[derive(Clone)]
struct Walker;

impl Game for Walker {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn the_engine_reloads_a_sidecar_sheet_while_the_game_runs() {
    use voidlith::headless::HeadlessGame;
    let dir = copies("engine", &["walk_cycle_sheet.png", "walk_cycle_sheet.json"]);
    let png = dir.join("walk_cycle_sheet.png");
    let mut cfg = Config::new("walker");
    cfg.gfx = GfxConfig {
        virtual_size: (32, 32),
        guard: 0,
        max_sprites: 128,
        max_particles: 16,
        ..Default::default()
    };
    let mut game = HeadlessGame::new(&cfg, 1, move |ctx: &mut Ctx| {
        ctx.hot_reload.enabled = true;
        ctx.assets.load_sheet(ctx.gfx, "walk", &png, Pivot::TopLeft).unwrap();
        Walker
    })
    .unwrap();
    game.step();
    let id = game.engine.assets.find("walk").unwrap();
    assert_eq!(game.engine.assets.sheet(id).durations_ms, vec![100, 100]);

    let json = dir.join("walk_cycle_sheet.json");
    let text = std::fs::read_to_string(&json).unwrap().replacen("\"duration\": 100", "\"duration\": 40", 1);
    std::fs::write(&json, text).unwrap();
    touch(&json, 2);
    for _ in 0..31 {
        game.step(); // files are checked every 30 ticks
    }
    assert_eq!(game.engine.assets.sheet(id).durations_ms, vec![40, 100]);
}

#[test]
fn a_png_with_a_sidecar_ignores_the_grid() {
    use voidlith::assets::Grid;
    let dir = copies("sidecar_over_grid", &["walk_cycle_sheet.png", "walk_cycle_sheet.json"]);
    let png = dir.join("walk_cycle_sheet.png");
    // An 8 x 8 grid would cut the 32 x 16 image into eight cells and tags `row0`, `row1`.
    let got = decode_sheet_with(&png, LoadOpts::new(Pivot::TopLeft).grid(Grid::new(8, 8))).unwrap();
    assert_eq!(got.origin, SheetOrigin::Sidecar { app: "Pixl".to_string() });
    let d = got.decoded;
    assert_eq!((d.frame_count, d.size), (2, (16, 16)));
    assert_eq!(d.tags.iter().map(|t| (t.name.as_str(), t.from, t.to)).collect::<Vec<_>>(), [("walk", 0, 1)]);

    // Without its sidecar, the same load is cut by the grid.
    std::fs::remove_file(dir.join("walk_cycle_sheet.json")).unwrap();
    let got = decode_sheet_with(&png, LoadOpts::new(Pivot::TopLeft).grid(Grid::new(8, 8))).unwrap();
    assert_eq!(got.origin, SheetOrigin::Grid(Grid::new(8, 8)));
}

#[test]
fn a_json_beside_the_png_that_is_not_json_is_ignored_until_a_sidecar_is_saved() {
    use voidlith::assets::Grid;
    let dir = copies("not_json", &["walk_cycle_sheet.png"]);
    let (png, json) = (dir.join("walk_cycle_sheet.png"), dir.join("walk_cycle_sheet.json"));
    let sidecar = std::fs::read_to_string(Path::new(SHEETS).join("walk_cycle_sheet.json")).unwrap();
    // Empty, half saved, and not text at all.
    let broken: [&[u8]; 3] = [b"", &sidecar.as_bytes()[..sidecar.len() / 2], &[0xff, 0xfe, 0x00, 0x7b]];
    for text in broken {
        std::fs::write(&json, text).unwrap();
        let got = decode_sheet_with(&png, LoadOpts::new(Pivot::TopLeft)).unwrap_or_else(|e| panic!("ignored, not refused: {e}"));
        assert_eq!((got.origin, got.decoded.frame_count), (SheetOrigin::Image, 1), "one frame");
        let got = decode_sheet_with(&png, LoadOpts::new(Pivot::TopLeft).grid(Grid::new(16, 16))).unwrap();
        assert_eq!((got.origin, got.decoded.frame_count), (SheetOrigin::Grid(Grid::new(16, 16)), 2), "cut by its grid");
    }

    // Loaded while the sidecar is half saved, the sheet reloads once the save is complete.
    std::fs::write(&json, &sidecar[..sidecar.len() / 2]).unwrap();
    let mut h = headless();
    let mut assets = Assets::default();
    let id = assets.load_sheet(&mut h.renderer, "walk", &png, Pivot::TopLeft).unwrap();
    assert_eq!(assets.sheet_origin(id), Some(&SheetOrigin::Image));
    std::fs::write(&json, &sidecar).unwrap();
    touch(&json, 2);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(assets.sheet_origin(id), Some(&SheetOrigin::Sidecar { app: "Pixl".to_string() }));
    assert_eq!(assets.sheet(id).tags[0].name, "walk");
    assert!(assets.take_errors().is_empty());
}
