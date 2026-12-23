//! Bare PNG sheets: a strip or grid of frames that no file describes, cut by the frame size,
//! margin and spacing the load options give (`LoadOpts::grid`).

use super::anim::Rect;
#[cfg(feature = "aseprite")]
use super::anim::{AnimDirection, Tag};
#[cfg(feature = "aseprite")]
use super::decode::{Decoded, LoadOpts, RawAuxLayers, decode_png, locate};
#[cfg(feature = "aseprite")]
use super::sheet::{self, SheetSource, SourceFrame};
#[cfg(feature = "aseprite")]
use std::path::{Path, PathBuf};

/// How a bare PNG sheet is cut: cells of `frame` pixels, `margin` pixels in from the image's
/// top and left edges, `spacing` pixels apart. Cells that do not fit the image whole are left
/// out.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Grid {
    pub frame: (u32, u32),
    pub margin: u32,
    pub spacing: u32,
}

impl Grid {
    /// Cells of `w` by `h` pixels, with no margin and no spacing.
    pub fn new(w: u32, h: u32) -> Grid {
        Grid { frame: (w, h), margin: 0, spacing: 0 }
    }

    pub fn margin(mut self, margin: u32) -> Grid {
        self.margin = margin;
        self
    }

    pub fn spacing(mut self, spacing: u32) -> Grid {
        self.spacing = spacing;
        self
    }

    /// Every cell of an image of `size`, left to right, then top to bottom, with its row.
    /// No cells when the frame size has a zero side.
    pub fn cells(self, (iw, ih): (u32, u32)) -> impl Iterator<Item = (u32, Rect)> {
        let (fw, fh) = self.frame;
        let fits = move |len: u32, cell: u32| {
            if cell == 0 || len < self.margin + cell {
                0
            } else {
                (len - self.margin - cell) / (cell + self.spacing) + 1
            }
        };
        let (columns, rows) = (fits(iw, fw), fits(ih, fh));
        (0..rows).flat_map(move |r| {
            (0..columns).map(move |c| {
                let at = |i: u32, cell: u32| (self.margin + i * (cell + self.spacing)) as i32;
                (
                    r,
                    Rect {
                        x: at(c, fw),
                        y: at(r, fh),
                        w: fw as i32,
                        h: fh as i32,
                    },
                )
            })
        })
    }
}

/// How long each frame of a bare PNG sheet shows.
#[cfg(feature = "aseprite")]
pub(crate) const FRAME_MS: u32 = 100;

/// Decodes a bare PNG sheet. With `opts.grid`, its cells are the frames, numbered row by row
/// after fully clear cells are dropped, and each grid row that keeps a frame is a tag
/// `row<n>` (n is the row in the grid), forward, looping, 100 ms a frame. Without a grid the
/// whole image is one frame and there are no tags. `opts.pivot` applies to every frame, on
/// the cell. The lighting side files are cut with the same cells; every side file's path is
/// pushed onto `files`.
#[cfg(feature = "aseprite")]
pub fn decode_grid(path: &Path, opts: LoadOpts, files: &mut Vec<PathBuf>) -> Result<Decoded, String> {
    let (iw, ih, rgba) = decode_png(path)?;
    let (size, frames, tags) = match opts.grid {
        None => (
            (iw, ih),
            vec![SourceFrame {
                rect: Rect {
                    x: 0,
                    y: 0,
                    w: iw as i32,
                    h: ih as i32,
                },
                offset: (0, 0),
                duration_ms: FRAME_MS,
            }],
            Vec::new(),
        ),
        Some(grid) => {
            let (frames, tags) = cut(grid, (iw, ih), &rgba).map_err(|e| locate(path, e))?;
            (grid.frame, frames, tags)
        }
    };
    let aux = RawAuxLayers::load(path, (iw, ih), None, files)?;
    let source = SheetSource {
        image: (iw, ih, rgba),
        aux,
        size,
        frames,
        tags,
        slices: Vec::new(),
        events: Vec::new(),
    };
    Ok(sheet::build(source, opts))
}

/// The frames and `row<n>` tags of `grid` on an image.
#[cfg(feature = "aseprite")]
pub(crate) fn cut(grid: Grid, (iw, ih): (u32, u32), rgba: &[u8]) -> Result<(Vec<SourceFrame>, Vec<Tag>), String> {
    let (fw, fh) = grid.frame;
    let describe = || format!("a grid of {fw}x{fh} cells with margin {} and spacing {}", grid.margin, grid.spacing);
    if fw == 0 || fh == 0 {
        return Err(format!("{} has no cells: a frame needs a size", describe()));
    }
    let mut frames = Vec::new();
    let mut tags: Vec<Tag> = Vec::new();
    let mut cells = grid.cells((iw, ih)).peekable();
    if cells.peek().is_none() {
        return Err(format!("{} does not fit the {iw}x{ih} image", describe()));
    }
    for (row, rect) in cells {
        let clear = (rect.y..rect.y + rect.h).all(|y| (rect.x..rect.x + rect.w).all(|x| rgba[((y as u32 * iw + x as u32) * 4 + 3) as usize] == 0));
        if clear {
            continue;
        }
        let name = format!("row{row}");
        let i = frames.len();
        match tags.last_mut() {
            Some(tag) if tag.name == name => tag.to = i,
            _ => tags.push(Tag {
                name,
                from: i,
                to: i,
                direction: AnimDirection::Forward,
                repeat: 0,
                event: None,
            }),
        }
        frames.push(SourceFrame {
            rect,
            offset: (0, 0),
            duration_ms: FRAME_MS,
        });
    }
    if frames.is_empty() {
        return Err(format!("every cell of {} on the {iw}x{ih} image is clear", describe()));
    }
    Ok((frames, tags))
}
