//! The one step every sprite sheet goes through, whatever file it came from: a source
//! describes its frames as rectangles in one image, and `build` trims them, places their
//! pivots, keys their slices, cuts their panels and gives them their lighting data.

use super::anim::{Rect, Slice, SliceKey, Tag};
use super::decode::{Decoded, FrameImage, SheetLayout, LoadOpts, Normals, RawAuxLayers, cut, decode_aseprite_with, decode_png, locate};
use super::grid::{Grid, decode_grid};
use super::sidecar;
use std::path::{Path, PathBuf};

/// What a loaded sprite sheet came from, so tools know whether and where they may write it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SheetOrigin {
    /// An `.aseprite` or `.ase` file.
    Aseprite,
    /// A PNG and its Aseprite JSON sidecar (`sidecar_path`); `app` is the sidecar's
    /// `meta.app`, the tool that wrote it (empty when it says none).
    Sidecar { app: String },
    /// A bare PNG cut by this grid (`LoadOpts::grid`).
    Grid(Grid),
    /// A bare PNG with no grid: one still frame.
    Image,
}

/// A sheet decoded by `decode_sheet_with`, with what it came from and every file it depends on.
pub struct DecodedSheet {
    pub decoded: Decoded,
    pub origin: SheetOrigin,
    /// The image or `.aseprite` file first, then for a PNG its sidecar and its five side
    /// files, also those that do not exist, so creating one later counts as a change.
    pub files: Vec<PathBuf>,
}

/// Where the Aseprite JSON sidecar of the PNG `png` is: `<stem>.json` beside it.
pub fn sidecar_path(png: &Path) -> PathBuf {
    png.with_extension("json")
}

/// Decodes a sprite sheet from any file the engine reads one from, without touching the GPU.
/// In this order: an `.aseprite` or `.ase` file; a PNG with its sidecar (`sidecar_path`,
/// holding `frames` and a `meta.image` that names this PNG; any other file there, JSON or
/// not, is ignored), whatever grid `opts` gives; a PNG cut by `opts.grid` (`decode_grid`); a PNG as
/// one frame. A PNG's frames take their lighting from its side files, cut with the same
/// rectangles.
pub fn decode_sheet_with(path: &Path, opts: LoadOpts) -> Result<DecodedSheet, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "aseprite" || ext == "ase" {
        let decoded = decode_aseprite_with(path, opts)?;
        return Ok(DecodedSheet { decoded, origin: SheetOrigin::Aseprite, files: vec![path.to_path_buf()] });
    }
    let json = sidecar_path(path);
    let mut files = vec![path.to_path_buf(), json.clone()];
    let sidecar = match crate::files::read_to_string(&json) {
        Ok(text) => decode_with_sidecar(path, &text, opts, &mut files)?,
        // Not there, or not text: not a sidecar.
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData) => None,
        Err(e) => return Err(locate(&json, e.to_string())),
    };
    match sidecar {
        Some((decoded, app)) => Ok(DecodedSheet { decoded, origin: SheetOrigin::Sidecar { app }, files }),
        None => {
            let decoded = decode_grid(path, opts, &mut files)?;
            Ok(DecodedSheet { decoded, origin: opts.grid.map_or(SheetOrigin::Image, SheetOrigin::Grid), files })
        }
    }
}

/// Decodes the PNG at `path` through `text` as its sidecar, with the lighting of its side
/// files (pushed onto `files`), and gives the sheet and the sidecar's `meta.app`; `None` when
/// `text` is not that PNG's sidecar.
pub(crate) fn decode_with_sidecar(path: &Path, text: &str, opts: LoadOpts, files: &mut Vec<PathBuf>) -> Result<Option<(Decoded, String)>, String> {
    let png = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let Some(s) = sidecar::parse(text, png).map_err(|e| locate(&sidecar_path(path), e))? else { return Ok(None) };
    let image = decode_png(path)?;
    let aux = RawAuxLayers::load(path, (image.0, image.1), None, files)?;
    let source = SheetSource { image, aux, size: s.size, frames: s.frames, tags: s.tags, slices: s.slices, events: s.events };
    Ok(Some((build(source, opts), s.app)))
}

/// A sprite sheet as its source file describes it, before trimming.
pub(crate) struct SheetSource {
    /// Width, height and RGBA pixels of the image every frame is cut from.
    pub image: (u32, u32, Vec<u8>),
    /// The image's lighting data, as big as the image: side files, or data layers stacked
    /// as the frames are.
    pub aux: RawAuxLayers,
    /// Every frame's untrimmed size.
    pub size: (u32, u32),
    pub frames: Vec<SourceFrame>,
    pub tags: Vec<Tag>,
    pub slices: Vec<SourceSlice>,
    /// Frame events: frame index and text.
    pub events: Vec<(usize, String)>,
}

/// One frame of a `SheetSource`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SourceFrame {
    /// Where its pixels are in the image.
    pub rect: Rect,
    /// Where the rectangle's top-left lands on the untrimmed frame (a trimmed export's
    /// `spriteSourceSize`); pixels outside the untrimmed frame are dropped.
    pub offset: (i32, i32),
    pub duration_ms: u32,
}

/// A slice of a `SheetSource`, with its keys.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SourceSlice {
    pub name: String,
    pub data: Option<String>,
    pub keys: Vec<SourceKey>,
}

/// A slice key: from frame `from` on, until the next key.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SourceKey {
    pub from: usize,
    /// On the untrimmed frame.
    pub rect: Rect,
    /// The middle of its nine-slice grid, relative to `rect`'s top-left.
    pub center: Option<Rect>,
    /// Its pivot point, relative to `rect`'s top-left.
    pub pivot: Option<(i32, i32)>,
}

/// Turns a sheet's source into its decoded sheet: each frame trimmed to its visible pixels
/// with its lighting data; its pivot from the `pivot` slice (its own pivot point, else its
/// top-left), else `opts.pivot` on the untrimmed frame; slice keys relative to that pivot;
/// and a panel for each slice with a nine-slice key, cut from the frame of its first one.
pub(crate) fn build(source: SheetSource, opts: LoadOpts) -> Decoded {
    let SheetSource {
        image: (iw, ih, img),
        aux,
        size: (w, h),
        frames: sources,
        tags,
        slices: sources_slices,
        events,
    } = source;
    let normals = opts.normals;
    let n = sources.len();
    let places: Vec<Place> = sources.iter().map(|f| Place::new(f, (w, h), (iw, ih))).collect();

    let mut frames = Vec::with_capacity(n);
    let mut pivots = Vec::with_capacity(n);
    let mut trimmed = Vec::with_capacity(n);
    for (i, at) in places.iter().enumerate() {
        let (vx0, vy0, vx1, vy1) = at.visible;
        // Bounding box of the visible pixels, in the image.
        let (mut x0, mut y0, mut x1, mut y1) = (vx1, vy1, vx0, vy0);
        for y in vy0..vy1 {
            for x in vx0..vx1 {
                if img[((y * iw + x) * 4 + 3) as usize] != 0 {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x + 1);
                    y1 = y1.max(y + 1);
                }
            }
        }
        // On the untrimmed frame; an empty frame keeps its top-left pixel, transparent.
        let (cx, cy, tw, th) = if x0 >= x1 {
            (0, 0, 1, 1)
        } else {
            (x0 as i32 - at.base.0, y0 as i32 - at.base.1, x1 - x0, y1 - y0)
        };
        trimmed.push((at.base.0 + cx, at.base.1 + cy));
        let (rgba, lit) = at.cut(&img, iw, &aux, (cx, cy), (tw, th), normals);

        let (px, py) = match key_on(&sources_slices, "pivot", i) {
            Some(k) => {
                let (ox, oy) = k.pivot.unwrap_or((0, 0));
                (k.rect.x + ox, k.rect.y + oy)
            }
            None => opts.pivot.resolve(w, h),
        };
        pivots.push((px, py));
        frames.push(FrameImage {
            w: tw,
            h: th,
            rgba,
            aux: lit,
            pivot: (px - cx, py - cy),
        });
    }
    let durations_ms = sources.iter().map(|f| f.duration_ms).collect();

    let slices = sources_slices
        .iter()
        .map(|sl| Slice {
            name: sl.name.clone(),
            data: sl.data.clone(),
            keys: (0..n)
                .map(|i| {
                    let k = last_key(sl, i)?;
                    let (px, py) = pivots[i];
                    Some(SliceKey {
                        rect: Rect {
                            x: k.rect.x - px,
                            y: k.rect.y - py,
                            ..k.rect
                        },
                        center: k.center,
                        pivot: k.pivot,
                    })
                })
                .collect(),
        })
        .collect();

    let mut panels = Vec::new();
    for sl in &sources_slices {
        let Some((key, center)) = sl.keys.iter().find_map(|k| Some((k, k.center?))) else { continue };
        let Some(at) = places.get(key.from.min(n.saturating_sub(1))) else { continue };
        let split = |at: i32, len: i32, whole: i32| {
            let whole = whole.max(0) as u32;
            let near = at.clamp(0, whole as i32) as u32;
            let middle = (len.max(0) as u32).min(whole - near);
            [near, middle, whole - near - middle]
        };
        let (columns, rows) = (split(center.x, center.w, key.rect.w), split(center.y, center.h, key.rect.h));
        for r in 0..3 {
            for c in 0..3 {
                let x = key.rect.x + columns[..c].iter().sum::<u32>() as i32;
                let y = key.rect.y + rows[..r].iter().sum::<u32>() as i32;
                // A piece of no size is never drawn; one clear pixel holds its place.
                let (pw, ph) = (columns[c].max(1), rows[r].max(1));
                let (mut rgba, lit) = at.cut(&img, iw, &aux, (x, y), (pw, ph), normals);
                if columns[c] == 0 || rows[r] == 0 {
                    rgba.fill(0);
                }
                frames.push(FrameImage {
                    w: pw,
                    h: ph,
                    rgba,
                    aux: lit,
                    pivot: (0, 0),
                });
            }
        }
        panels.push((sl.name.clone(), columns, rows));
    }
    Decoded {
        images: frames,
        frame_count: n,
        durations_ms,
        tags,
        size: (w, h),
        slices,
        panels,
        events,
        layout: SheetLayout {
            image: (iw, ih),
            cells: sources.iter().map(|f| f.rect).collect(),
            trimmed,
            untrimmed: places.iter().map(|p| p.base).collect(),
            pivots: places.iter().zip(&pivots).map(|(p, (px, py))| (p.base.0 + px, p.base.1 + py)).collect(),
        },
    }
}

/// Where a frame is in its sheet's image.
struct Place {
    /// The untrimmed frame's top-left.
    base: (i32, i32),
    /// The pixels of the image that are the frame's: `x0, y0, x1, y1`.
    visible: (u32, u32, u32, u32),
}

impl Place {
    fn new(f: &SourceFrame, (w, h): (u32, u32), (iw, ih): (u32, u32)) -> Place {
        let base = (f.rect.x - f.offset.0, f.rect.y - f.offset.1);
        let lo = |a: i32, b: i32| a.max(b).max(0) as u32;
        let (x0, y0) = (lo(f.rect.x, base.0), lo(f.rect.y, base.1));
        let x1 = ((f.rect.x + f.rect.w).min(base.0 + w as i32).max(0) as u32).min(iw).max(x0);
        let y1 = ((f.rect.y + f.rect.h).min(base.1 + h as i32).max(0) as u32).min(ih).max(y0);
        Place {
            base,
            visible: (x0.min(x1), y0.min(y1), x1, y1),
        }
    }

    /// The `w` by `h` pixels at `x`, `y` of the untrimmed frame and their lighting data;
    /// pixels that are not the frame's are clear.
    fn cut(&self, img: &[u8], iw: u32, aux: &RawAuxLayers, (x, y): (i32, i32), (w, h): (u32, u32), normals: Normals) -> (Vec<u8>, Option<Vec<u8>>) {
        let at = (self.base.0 + x, self.base.1 + y);
        let rgba = cut(img, iw, at, (w, h), self.visible);
        let lit = aux.cut(at, (w, h), self.visible).slice(Some(&rgba), (0, 0, w, h), normals);
        (rgba, lit)
    }
}

/// The key of slice `name` (in any letter case) on frame `i`.
fn key_on<'a>(slices: &'a [SourceSlice], name: &str, i: usize) -> Option<&'a SourceKey> {
    last_key(slices.iter().find(|s| s.name.trim().eq_ignore_ascii_case(name))?, i)
}

/// A slice's last key at or before frame `i`.
fn last_key(slice: &SourceSlice, i: usize) -> Option<&SourceKey> {
    slice.keys.iter().filter(|k| k.from <= i).max_by_key(|k| k.from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::anim::{AnimDirection, Pivot};

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    /// A 5x3 image: frame 0 is the red 2x2 at its top-left, frame 1 the green pixel at
    /// (2, 0), trimmed from a 3x3 frame whose bottom-right it was.
    fn image() -> (u32, u32, Vec<u8>) {
        let mut px = vec![0u8; 5 * 3 * 4];
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            px[(y * 5 + x) * 4..][..4].copy_from_slice(&RED);
        }
        px[2 * 4..][..4].copy_from_slice(&GREEN);
        (5, 3, px)
    }

    fn source(aux: RawAuxLayers) -> SheetSource {
        let key = |from, rect, center, pivot| SourceKey { from, rect, center, pivot };
        SheetSource {
            image: image(),
            aux,
            size: (3, 3),
            frames: vec![
                SourceFrame {
                    rect: rect(0, 0, 2, 2),
                    offset: (0, 0),
                    duration_ms: 100,
                },
                SourceFrame {
                    rect: rect(2, 0, 1, 1),
                    offset: (2, 2),
                    duration_ms: 250,
                },
            ],
            tags: vec![Tag {
                name: "walk".into(),
                from: 0,
                to: 1,
                direction: AnimDirection::PingPong,
                repeat: 2,
                event: Some("step".into()),
            }],
            slices: vec![
                SourceSlice {
                    name: "Pivot".into(),
                    data: None,
                    keys: vec![key(1, rect(1, 1, 1, 1), None, Some((0, 1)))],
                },
                SourceSlice {
                    name: "hitbox".into(),
                    data: Some("solid".into()),
                    keys: vec![key(0, rect(0, 0, 2, 2), None, None)],
                },
                SourceSlice {
                    name: "box".into(),
                    data: None,
                    keys: vec![key(0, rect(0, 0, 3, 3), Some(rect(1, 1, 1, 1)), None)],
                },
            ],
            events: vec![(1, "land".into())],
        }
    }

    #[test]
    fn build_trims_frames_places_pivots_and_keys_slices_from_any_source() {
        let d = build(source(RawAuxLayers::none(5)), LoadOpts::new(Pivot::BottomCenter));
        assert_eq!(d.frame_count, 2);
        assert_eq!(d.size, (3, 3));
        assert_eq!(d.durations_ms, vec![100, 250]);
        assert_eq!(d.tags[0].name, "walk");
        assert_eq!(d.events, vec![(1, "land".to_string())]);

        // Frame 0 keeps the caller's pivot, the bottom centre of the 3x3 frame.
        let f0 = &d.images[0];
        assert_eq!((f0.w, f0.h, f0.pivot), (2, 2, (1, 3)));
        assert_eq!(f0.rgba, [RED; 4].concat());
        assert_eq!(f0.aux, None);
        // Frame 1 sits at (2, 2) of its frame; the pivot slice puts its pivot at (1, 2).
        let f1 = &d.images[1];
        assert_eq!((f1.w, f1.h, f1.pivot), (1, 1, (-1, 0)));
        assert_eq!(f1.rgba, GREEN.to_vec());
        // In the image: frame 1's untrimmed frame starts 2 above the top, so its pivot is at (1, 0).
        assert_eq!(d.layout.untrimmed, vec![(0, 0), (0, -2)]);
        assert_eq!(d.layout.pivots, vec![(1, 3), (1, 0)]);

        // Slices are relative to each frame's pivot; slice names are found in any case.
        let hit = d.slices.iter().find(|s| s.name == "hitbox").unwrap();
        assert_eq!(hit.data.as_deref(), Some("solid"));
        assert_eq!(
            hit.keys,
            vec![
                Some(SliceKey {
                    rect: rect(-1, -3, 2, 2),
                    center: None,
                    pivot: None
                }),
                Some(SliceKey {
                    rect: rect(-1, -2, 2, 2),
                    center: None,
                    pivot: None
                })
            ]
        );
        let pivot = d.slices.iter().find(|s| s.name == "Pivot").unwrap();
        assert_eq!(pivot.keys[0], None);
    }

    #[test]
    fn build_cuts_panels_from_the_frame_alone() {
        let d = build(source(RawAuxLayers::none(5)), LoadOpts::default());
        assert_eq!(d.panels, vec![("box".to_string(), [1, 1, 1], [1, 1, 1])]);
        assert_eq!(d.images.len(), 2 + 9);
        let piece = |i: usize| &d.images[2 + i].rgba;
        assert_eq!(piece(0), &RED.to_vec());
        assert_eq!(piece(4), &RED.to_vec());
        // (2, 0) of the image is frame 1's pixel; frame 0's panel must not show it.
        assert_eq!(piece(2), &vec![0; 4]);
        assert_eq!(piece(8), &vec![0; 4]);
    }

    #[test]
    fn build_cuts_lighting_data_with_each_frames_rectangle() {
        let dir = std::env::temp_dir().join("voidlith_sheet_tests").join("aux");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("sheet.png");
        // Emissive: frame 0's top-left pixel glows, and so does frame 1's neighbour (3, 0).
        let mut glow = vec![0u8; 5 * 3 * 4];
        glow[..4].copy_from_slice(&[200, 200, 200, 255]);
        glow[3 * 4..][..4].copy_from_slice(&[200, 200, 200, 255]);
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, 5, 3);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&glow).unwrap();
        }
        std::fs::write(dir.join("sheet_e.png"), out).unwrap();
        let aux = RawAuxLayers::load(&png, (5, 3), None, &mut Vec::new()).unwrap();

        let d = build(source(aux), LoadOpts::default());
        let a0 = d.images[0].aux.as_ref().expect("frame 0 glows");
        assert_eq!(&a0[..4], &[128, 128, 200, 0]);
        assert_eq!(&a0[4..8], &[128, 128, 0, 0]);
        assert_eq!(d.images[1].aux, None);
        // The panel's top-left piece is frame 0's top-left pixel.
        assert_eq!(d.images[2].aux.as_deref(), Some(&[128, 128, 200, 0][..]));
    }
}
