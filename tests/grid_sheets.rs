//! Bare PNG grids played as sprite sheets (SPEC 17.1): a PNG strip or grid
//! loaded with only its frame size, and a margin and spacing, in the load options.
//!
//! `tests/assets/grid.png` (made by `grid_sheet.py`) is 24x15: 6x5 cells, margin 2, spacing
//! 1, three columns and two rows. Cell k holds a (k+1)x2 block at (1, 1) in the cell; the
//! last cell is empty; one stray pixel sits in the margin and one in the spacing.
//! `grid_e.png` lights one pixel of cell 1. `grid_full.png` also fills the last cell (3x3).
//! They need a GPU adapter (a software one is fine).

use voidlith::assets::{AnimDirection, Assets, Grid, LoadOpts, SheetOrigin, SpriteSheet};
use voidlith::headless::Headless;
use voidlith::prelude::*;
use std::path::{Path, PathBuf};

fn small() -> GfxConfig {
    GfxConfig {
        virtual_size: (64, 36),
        guard: 0,
        max_sprites: 64,
        max_particles: 16,
        ..Default::default()
    }
}

/// A fresh directory under the test build directory.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Copies fixtures into a fresh scratch directory under their own names.
fn copies(name: &str, files: &[&str]) -> PathBuf {
    let dir = scratch(name);
    for f in files {
        std::fs::copy(f, dir.join(Path::new(f).file_name().unwrap())).unwrap();
    }
    dir
}

/// The frame shown first, then after each of `ticks` ticks of 100 ms.
fn frames(sheet: &SpriteSheet, tag: &str, ticks: usize) -> Vec<u16> {
    let mut anim = sheet.tag(tag);
    let mut seen = vec![anim.frame];
    for _ in 0..ticks {
        anim.tick(sheet, 100.0);
        seen.push(anim.frame);
    }
    seen
}

#[test]
fn a_strip_of_large_frames_plays_every_frame_as_row0() {
    let dir = scratch("grid_strip");
    // Eight 192x192 cells in a row, each with a 20x40 block that moves down a pixel a frame.
    let (w, h_px) = (1536_u32, 192_u32);
    let mut px = vec![0_u8; (w * h_px * 4) as usize];
    for cell in 0..8 {
        for y in 100 + cell..140 + cell {
            for x in cell * 192 + 86..cell * 192 + 106 {
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[200, 80, 40, 255]);
            }
        }
    }
    let mut enc = png::Encoder::new(std::fs::File::create(dir.join("strip.png")).unwrap(), w, h_px);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&px).unwrap();
    let mut h = Headless::new(small(), 1).unwrap();
    let mut assets = Assets::default();
    let opts = LoadOpts::new(Pivot::BottomCenter).grid(Grid::new(192, 192));
    let id = assets.load_sheet_with(&mut h.renderer, "strip", dir.join("strip.png"), opts).unwrap();
    let sheet = assets.sheet(id);
    assert_eq!(sheet.frames.len(), 8);
    assert_eq!(sheet.size, (192, 192));
    assert_eq!(sheet.durations_ms, vec![100; 8]);
    assert_eq!(sheet.tags.len(), 1);
    let tag = &sheet.tags[0];
    assert_eq!((tag.name.as_str(), tag.from, tag.to, tag.direction, tag.repeat), ("row0", 0, 7, AnimDirection::Forward, 0));
    assert_eq!(frames(sheet, "row0", 9), vec![0, 1, 2, 3, 4, 5, 6, 7, 0, 1]);
}

/// `grid.png`'s cutting: 6x5 cells, margin 2, spacing 1.
fn cut() -> Grid {
    Grid::new(6, 5).margin(2).spacing(1)
}

#[test]
fn a_grid_with_margin_spacing_and_an_empty_cell_gives_its_frames_and_a_tag_per_row() {
    let dir = copies("grid_cut", &["tests/assets/grid.png"]);
    let mut h = Headless::new(small(), 1).unwrap();
    let mut assets = Assets::default();
    let id = assets
        .load_sheet_with(&mut h.renderer, "grid", dir.join("grid.png"), LoadOpts::new(Pivot::TopLeft).grid(cut()))
        .unwrap();
    let sheet = assets.sheet(id);
    assert_eq!(sheet.frames.len(), 5, "the empty last cell is dropped");
    assert_eq!(sheet.size, (6, 5));
    // Cell k holds a (k+1)x2 block: neither the margin's nor the spacing's stray pixel joined a frame.
    let sizes: Vec<_> = sheet.frames.iter().map(|&f| h.renderer.atlas.size(f)).collect();
    assert_eq!(sizes, vec![(1, 2), (2, 2), (3, 2), (4, 2), (5, 2)]);
    let tags: Vec<_> = sheet.tags.iter().map(|t| (t.name.as_str(), t.from, t.to, t.direction, t.repeat)).collect();
    assert_eq!(tags, vec![("row0", 0, 2, AnimDirection::Forward, 0), ("row1", 3, 4, AnimDirection::Forward, 0)]);
    assert_eq!(frames(sheet, "row1", 3), vec![3, 4, 3, 4]);
    assert_eq!(assets.sheet_origin(id), Some(&SheetOrigin::Grid(cut())));
}

#[test]
fn the_pivot_applies_to_every_cell_and_side_files_are_cut_with_the_grid() {
    let dir = copies("grid_pivot", &["tests/assets/grid.png", "tests/assets/grid_e.png"]);
    let mut h = Headless::new(small(), 1).unwrap();
    let mut assets = Assets::default();
    let id = assets
        .load_sheet_with(&mut h.renderer, "grid", dir.join("grid.png"), LoadOpts::new(Pivot::BottomCenter).grid(cut()))
        .unwrap();
    let sheet = assets.sheet(id);
    // The cell's bottom centre (3, 5), from each frame's trimmed top-left at (1, 1).
    for &f in &sheet.frames {
        assert_eq!(h.renderer.atlas.pivot(f), (2, 4));
    }
    let lit: Vec<_> = sheet.frames.iter().map(|&f| h.renderer.atlas.has_aux(f)).collect();
    assert_eq!(lit, vec![false, true, false, false, false], "only cell 1 has a lit pixel in grid_e.png");
}

#[test]
fn a_png_with_neither_a_sidecar_nor_a_grid_is_one_still_frame() {
    let dir = copies("grid_none", &["tests/assets/grid.png"]);
    let mut h = Headless::new(small(), 1).unwrap();
    let mut assets = Assets::default();
    let id = assets.load_sheet(&mut h.renderer, "still", dir.join("grid.png"), Pivot::TopLeft).unwrap();
    let sheet = assets.sheet(id);
    assert_eq!(sheet.frames.len(), 1);
    assert!(sheet.tags.is_empty());
    assert_eq!(sheet.size, (24, 15));
    // Trimmed from the stray pixel at (0, 0) to the ends of cell 2's and cell 4's blocks.
    assert_eq!(h.renderer.atlas.size(sheet.frames[0]), (20, 11));
    assert_eq!(assets.sheet_origin(id), Some(&SheetOrigin::Image));
}

/// Makes sure a file just written counts as changed even when the clock did not move.
fn touch(path: &Path, seconds_ahead: u64) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds_ahead);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

#[test]
fn a_saved_grid_png_reloads_cut_by_the_same_grid() {
    let dir = copies("grid_reload", &["tests/assets/grid.png"]);
    let path = dir.join("grid.png");
    let mut h = Headless::new(small(), 1).unwrap();
    let mut assets = Assets::default();
    let id = assets.load_sheet_with(&mut h.renderer, "grid", &path, LoadOpts::new(Pivot::TopLeft).grid(cut())).unwrap();
    let ids = assets.sheet(id).frames.clone();

    std::fs::copy("tests/assets/grid_full.png", &path).unwrap();
    touch(&path, 2);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    let sheet = assets.sheet(id);
    assert_eq!(sheet.frames.len(), 6, "the last cell has a frame now");
    assert_eq!(sheet.frames[..5], ids[..], "sprite ids are stable across a reload");
    assert_eq!(h.renderer.atlas.size(sheet.frames[5]), (3, 3));
    assert_eq!((sheet.tags[1].from, sheet.tags[1].to), (3, 5));

    // A side file that appears later is watched too.
    std::fs::copy("tests/assets/grid_e.png", dir.join("grid_e.png")).unwrap();
    touch(&dir.join("grid_e.png"), 4);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert!(h.renderer.atlas.has_aux(assets.sheet(id).frames[1]));
}

#[test]
fn a_grid_that_fits_no_cell_or_finds_only_clear_cells_is_refused() {
    let dir = copies("grid_refused", &["tests/assets/grid.png"]);
    let mut h = Headless::new(small(), 1).unwrap();
    let mut assets = Assets::default();
    let too_big = assets
        .load_sheet_with(&mut h.renderer, "big", dir.join("grid.png"), LoadOpts::new(Pivot::TopLeft).grid(Grid::new(25, 5)))
        .unwrap_err();
    assert!(too_big.contains("does not fit the 24x15 image"), "{too_big}");
    // Cells of 1x1 from (1, 1) on, two apart: none lands on a block, the margin or the spacing.
    let clear = assets
        .load_sheet_with(
            &mut h.renderer,
            "clear",
            dir.join("grid.png"),
            LoadOpts::new(Pivot::TopLeft).grid(Grid::new(1, 1).margin(1).spacing(30)),
        )
        .unwrap_err();
    assert!(clear.contains("is clear"), "{clear}");
    assert!(assets.find("big").is_none() && assets.find("clear").is_none(), "a refused load registers nothing");
}
