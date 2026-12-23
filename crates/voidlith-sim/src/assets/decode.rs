//! Pure CPU asset decoding: PNG, auxiliary lighting layers/side files, Aseprite files,
//! nine-slice panel cutting, and BMFont reading. Touches no GPU or `Renderer` state.

#[cfg(feature = "aseprite")]
use super::anim::AnimDirection;
#[cfg(feature = "aseprite")]
use super::sheet::{self, SheetSource, SourceFrame, SourceKey, SourceSlice};
use super::anim::{Pivot, Rect, Slice, SpriteSheet, Tag};
use super::grid::Grid;
use crate::types::{Panel, Sprite};
use std::path::{Path, PathBuf};

/// Prefixes an error with the file it is about, unless it already names it.
#[doc(hidden)]
pub fn locate(path: &Path, e: String) -> String {
    let p = path.display().to_string();
    if e.contains(&p) { e } else { format!("{p}: {e}") }
}

/// Decodes a PNG file to RGBA bytes: (width, height, pixels).
pub fn decode_png(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let file = crate::files::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    decode_png_from(file).map_err(|e| format!("{}: {e}", path.display()))
}

/// Decodes a PNG held in memory to straight-alpha RGBA.
pub fn decode_png_bytes(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    decode_png_from(std::io::Cursor::new(bytes))
}

fn decode_png_from(source: impl std::io::BufRead + std::io::Seek) -> Result<(u32, u32, Vec<u8>), String> {
    let err = |e: &dyn std::fmt::Display| e.to_string();
    let mut decoder = png::Decoder::new(source);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| err(&e))?;
    let size = reader.output_buffer_size().ok_or_else(|| err(&"image is too large"))?;
    let mut buf = vec![0u8; size];
    let info = reader.next_frame(&mut buf).map_err(|e| err(&e))?;
    let px = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        png::ColorType::GrayscaleAlpha => px.chunks(2).flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Indexed => return Err(err(&"indexed PNG was not expanded")),
    };
    Ok((info.width, info.height, rgba))
}

/// How normal maps are generated for a loaded sprite or tileset (SPEC.md section 17.2).
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub enum Normals {
    /// Flat normals unless a `height` layer / `_h.png` or painted `normal` / `_n.png` is present.
    #[default]
    Flat,
    /// Rounded edge normals derived from the opaque silhouette distance, `px` pixels deep (`1..=16`).
    Bevel(u32),
    /// Normals derived via 3x3 Sobel gradient from an Aseprite `height` layer or `_h.png` side file.
    FromHeight { strength: f32 },
}

impl Normals {
    /// Parses a Tiled `normals` property string: `""` / `"flat"`, `"bevel:N"` (`1..=16`),
    /// `"height"`, or `"height:S"` (positive float).
    pub fn parse(s: &str) -> Result<Normals, String> {
        let s = s.trim();
        if s.is_empty() || s.eq_ignore_ascii_case("flat") {
            return Ok(Normals::Flat);
        }
        if let Some(rest) = s.strip_prefix("bevel:").or_else(|| s.strip_prefix("BEVEL:")) {
            let n: u32 = rest.trim().parse().map_err(|_| format!("invalid normals value {s:?}: expected bevel:1..16"))?;
            if !(1..=16).contains(&n) {
                return Err(format!("invalid normals value {s:?}: bevel depth {n} must be in 1..=16"));
            }
            return Ok(Normals::Bevel(n));
        }
        if s.eq_ignore_ascii_case("height") {
            return Ok(Normals::FromHeight { strength: 1.0 });
        }
        if let Some(rest) = s.strip_prefix("height:").or_else(|| s.strip_prefix("HEIGHT:")) {
            let v: f32 = rest.trim().parse().map_err(|_| format!("invalid normals value {s:?}: expected height:S"))?;
            if !v.is_finite() || v <= 0.0 {
                return Err(format!("invalid normals value {s:?}: height strength must be positive"));
            }
            return Ok(Normals::FromHeight { strength: v });
        }
        Err(format!("invalid normals value {s:?}: expected flat, bevel:N, height, or height:S"))
    }
}

/// Options for loading a PNG or Aseprite sprite sheet (`load_png_with`, `load_aseprite_with`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LoadOpts {
    pub pivot: Pivot,
    pub normals: Normals,
    /// How to cut a bare PNG sheet into frames (`Grid`); a PNG with a sidecar, and an
    /// Aseprite file, ignore it.
    pub grid: Option<Grid>,
}

impl Default for LoadOpts {
    fn default() -> LoadOpts {
        LoadOpts { pivot: Pivot::Center, normals: Normals::Flat, grid: None }
    }
}

impl LoadOpts {
    pub fn new(pivot: Pivot) -> LoadOpts {
        LoadOpts { pivot, normals: Normals::Flat, grid: None }
    }

    pub fn normals(mut self, normals: Normals) -> LoadOpts {
        self.normals = normals;
        self
    }

    pub fn grid(mut self, grid: Grid) -> LoadOpts {
        self.grid = Some(grid);
        self
    }
}

/// Packs a 1-bit occluder flag (bit 7, `0x80`) and 7-bit gloss (`0..=127`) into `aux_atlas.a`.
#[inline]
pub fn pack_aux_alpha(occluder: bool, gloss: f32) -> u8 {
    let g = (gloss.clamp(0.0, 1.0) * 127.0).round() as u8;
    (if occluder { 0x80 } else { 0 }) | (g & 0x7f)
}

/// An image's width, height, RGBA pixels and lighting data, if it has any.
pub type LitImage = (u32, u32, Vec<u8>, Option<Vec<u8>>);

/// A PNG and the lighting data of its side files; every side file's path, present or not, is
/// pushed onto `files`.
#[cfg(test)]
pub(crate) fn decode_lit_png(path: &Path, files: &mut Vec<PathBuf>) -> Result<LitImage, String> {
    decode_lit_png_with(path, Normals::Flat, files)
}

/// Like `decode_lit_png`, applying automatic normal generation (`normals`) before painted `_n.png`.
#[doc(hidden)]
pub fn decode_lit_png_with(path: &Path, normals: Normals, files: &mut Vec<PathBuf>) -> Result<LitImage, String> {
    let (w, h, rgba) = decode_png(path)?;
    let aux = image_aux_with(path, (w, h), Some(&rgba), None, normals, files)?;
    Ok((w, h, rgba, aux))
}

/// Filename stem suffixes for auxiliary lighting side-files beside a base sprite image:
/// normal (`_n`), emissive (`_e`), occluder (`_o`), height (`_h`), and gloss (`_g`).
pub const AUX_SIDE_SUFFIXES: [&str; 5] = ["_n", "_e", "_o", "_h", "_g"];

/// Whether `path`'s file stem ends with one of `AUX_SIDE_SUFFIXES` (for example `hero_n.png`).
pub fn is_aux_side_file(path: &Path) -> bool {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    AUX_SIDE_SUFFIXES.iter().any(|suffix| stem.ends_with(suffix))
}

/// The side files that give a plain image `name.png` its lighting data: `name_n.png` (normal),
/// `name_e.png` (emissive), `name_o.png` (occluder), `name_h.png` (height) and `name_g.png`
/// (gloss), whether they exist or not.
pub fn side_files(image: &Path) -> [PathBuf; 5] {
    let stem = image.file_stem().unwrap_or_default().to_string_lossy();
    let ext = image.extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
    AUX_SIDE_SUFFIXES.map(|suffix| image.with_file_name(format!("{stem}{suffix}{ext}")))
}

/// Decoded lighting layers for a whole image (tileset or sprite), allowing per-tile or whole-image
/// normal generation (`Bevel` / `FromHeight`) before overlaying hand-painted `normal` pixels.
#[doc(hidden)]
pub struct RawAuxLayers {
    width: u32,
    height_layers: Vec<Vec<u8>>,
    paint_layers: Vec<(Data, Vec<u8>)>,
}

impl RawAuxLayers {
    /// No lighting data, for an image `width` pixels wide.
    #[cfg(feature = "aseprite")]
    pub(crate) fn none(width: u32) -> RawAuxLayers {
        RawAuxLayers { width, height_layers: Vec::new(), paint_layers: Vec::new() }
    }

    /// The part of every layer at `at`, `size` big, zero outside `clip` (as `cut`).
    #[cfg(feature = "aseprite")]
    pub(crate) fn cut(&self, at: (i32, i32), size: (u32, u32), clip: (u32, u32, u32, u32)) -> RawAuxLayers {
        RawAuxLayers {
            width: size.0,
            height_layers: self.height_layers.iter().map(|l| cut(l, self.width, at, size, clip)).collect(),
            paint_layers: self.paint_layers.iter().map(|(kind, l)| (*kind, cut(l, self.width, at, size, clip))).collect(),
        }
    }

    #[doc(hidden)]
    pub fn load(image: &Path, size: (u32, u32), aseprite: Option<&Path>, files: &mut Vec<PathBuf>) -> Result<RawAuxLayers, String> {
        let (w, h) = size;
        let wrong_size = |p: &Path, (fw, fh): (u32, u32)| format!("{} is {fw}x{fh}, but the image {} it lights is {w}x{h}", p.display(), image.display());
        let mut height_layers = Vec::new();
        let mut paint_layers = Vec::new();
        if let Some(path) = aseprite {
            #[cfg(feature = "aseprite")]
            {
                files.push(path.to_path_buf());
                let (ase, _) = read_aseprite(path)?;
                let canvas = (ase.width() as u32, ase.height() as u32);
                if canvas != size {
                    return Err(wrong_size(path, canvas));
                }
                for (id, kind) in data_layers(&ase) {
                    let raw = ase.layer(id).frame(0).image().into_raw();
                    if matches!(kind, Data::Height) {
                        height_layers.push(raw);
                    } else {
                        paint_layers.push((kind, raw));
                    }
                }
            }
            #[cfg(not(feature = "aseprite"))]
            {
                return Err(format!("{}: Aseprite files cannot be read: the engine was built without its `aseprite` feature", path.display()));
            }
        } else {
            let sides = side_files(image);
            for p in &sides {
                files.push(p.clone());
            }
            if crate::files::is_file(&sides[3]) {
                let (fw, fh, px) = decode_png(&sides[3])?;
                if (fw, fh) != size {
                    return Err(wrong_size(&sides[3], (fw, fh)));
                }
                height_layers.push(px);
            }
            for (path, kind) in [(&sides[0], Data::Normal), (&sides[1], Data::Emissive), (&sides[2], Data::Occluder), (&sides[4], Data::Gloss)] {
                if !crate::files::is_file(path) {
                    continue;
                }
                let (fw, fh, px) = decode_png(path)?;
                if (fw, fh) != size {
                    return Err(wrong_size(path, (fw, fh)));
                }
                paint_layers.push((kind, px));
            }
        }
        Ok(RawAuxLayers { width: w, height_layers, paint_layers })
    }

    /// Builds the aux buffer for rectangle `(x0, y0, x1, y1)` using `tile_rgba` (sized `(x1-x0)x(y1-y0)`)
    /// and `normals` generation mode, with painted `normal` pixels overriding generated ones.
    #[doc(hidden)]
    pub fn slice(&self, tile_rgba: Option<&[u8]>, rect: (u32, u32, u32, u32), normals: Normals) -> Option<Vec<u8>> {
        let (x0, y0, x1, y1) = rect;
        let (tw, th) = (x1 - x0, y1 - y0);
        let mut aux = flat_aux(tw, th);
        let mut painted = false;
        if let (Normals::Bevel(px), Some(rgba)) = (normals, tile_rgba) {
            painted |= generate_bevel_normals(rgba, tw, th, px, &mut aux);
        }
        let height_strength = match normals {
            Normals::FromHeight { strength } => Some(strength),
            Normals::Flat => Some(1.0),
            Normals::Bevel(_) => None,
        };
        if let Some(strength) = height_strength {
            for hsrc in &self.height_layers {
                painted |= generate_height_normals(tile_rgba, hsrc, self.width, rect, strength, &mut aux);
            }
        }
        for (kind, src) in &self.paint_layers {
            painted |= paint_data(*kind, src, self.width, rect, &mut aux);
        }
        painted.then_some(aux)
    }
}

/// Per-pixel lighting data for a plain image of `size`, in the aux atlas's layout (8.5), or
/// `None` when nothing gives it any. From the first frame of the Aseprite file `aseprite`'s
/// data layers when one is named, whose canvas must have the image's size; otherwise from the
/// image's side files that exist, each of the image's size. The files read, or that a save
/// would make read (every side file, when no Aseprite file is named), are pushed onto `files`.
#[cfg(test)]
pub(crate) fn image_aux(image: &Path, size: (u32, u32), aseprite: Option<&Path>, files: &mut Vec<PathBuf>) -> Result<Option<Vec<u8>>, String> {
    image_aux_with(image, size, None, aseprite, Normals::Flat, files)
}

/// Like `image_aux`, also supporting automatic normal generation (`Bevel` / `FromHeight`) over
/// `color_rgba` (required for `Bevel`) with painted `normal` / `_n.png` always taking precedence.
pub(crate) fn image_aux_with(
    image: &Path,
    size: (u32, u32),
    color_rgba: Option<&[u8]>,
    aseprite: Option<&Path>,
    normals: Normals,
    files: &mut Vec<PathBuf>,
) -> Result<Option<Vec<u8>>, String> {
    let raw = RawAuxLayers::load(image, size, aseprite, files)?;
    Ok(raw.slice(color_rgba, (0, 0, size.0, size.1), normals))
}

#[derive(Copy, Clone)]
enum Data {
    Normal,
    Emissive,
    Occluder,
    #[cfg(feature = "aseprite")]
    Height,
    Gloss,
}

/// Lighting data that changes nothing: a flat normal, no glow, no occluder, no gloss.
pub(crate) fn flat_aux(w: u32, h: u32) -> Vec<u8> {
    [128, 128, 0, 0].repeat((w * h) as usize)
}

/// Generates rounded silhouette bevel normals into `aux.rg` for opaque pixels (`alpha >= 128`)
/// within `px` (`1..=16`) pixels of a transparent pixel or sprite border. Returns whether any
/// pixel received a non-flat normal.
pub(crate) fn generate_bevel_normals(rgba: &[u8], w: u32, h: u32, px: u32, aux: &mut [u8]) -> bool {
    let radius = px.clamp(1, 16) as i32;
    let (wi, hi) = (w as i32, h as i32);
    if wi == 0 || hi == 0 {
        return false;
    }
    let is_opaque = |x: i32, y: i32| -> bool {
        if x < 0 || y < 0 || x >= wi || y >= hi {
            return false;
        }
        rgba[((y * wi + x) * 4 + 3) as usize] >= 128
    };
    let max_d = (radius as f32) + 1.0;
    let mut dist = vec![0.0f32; (w * h) as usize];
    for y in 0..hi {
        for x in 0..wi {
            if !is_opaque(x, y) {
                continue;
            }
            let mut best_sq = (radius + 1) * (radius + 1);
            for dy in -radius..=radius {
                let dy2 = dy * dy;
                if dy2 >= best_sq {
                    continue;
                }
                for dx in -radius..=radius {
                    let d2 = dx * dx + dy2;
                    if d2 < best_sq && !is_opaque(x + dx, y + dy) {
                        best_sq = d2;
                    }
                }
            }
            dist[(y * wi + x) as usize] = (best_sq as f32).sqrt().min(max_d);
        }
    }
    let d_at = |x: i32, y: i32| -> f32 {
        if x < 0 || y < 0 || x >= wi || y >= hi { 0.0 } else { dist[(y * wi + x) as usize] }
    };
    let mut wrote = false;
    for y in 0..hi {
        for x in 0..wi {
            let d = dist[(y * wi + x) as usize];
            if d <= 0.0 || d > radius as f32 {
                continue;
            }
            // Distance grows inward; negate gradient so normal points outward toward the edge.
            let gx = -(d_at(x + 1, y) - d_at(x - 1, y));
            let gy = -(d_at(x, y + 1) - d_at(x, y - 1));
            let len = (gx * gx + gy * gy).sqrt();
            if len <= 1e-4 {
                continue;
            }
            let falloff = (1.0 - (d - 1.0) / radius as f32).clamp(0.0, 1.0) * 0.85;
            let nx = (gx / len) * falloff;
            let ny = (gy / len) * falloff;
            let out = &mut aux[((y * wi + x) * 4) as usize..][..4];
            out[0] = ((nx * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
            out[1] = ((ny * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
            wrote = true;
        }
    }
    wrote
}

/// Generates normal vectors into `aux.rg` via a 3x3 Sobel filter over a grayscale `height` layer
/// or `_h.png` side file (`src`, `width` pixels wide) inside `x0..x1` by `y0..y1`. Transparent
/// neighbors clamp to the center pixel's height so silhouette borders do not spike.
pub(crate) fn generate_height_normals(
    color_rgba: Option<&[u8]>,
    src: &[u8],
    width: u32,
    (x0, y0, x1, y1): (u32, u32, u32, u32),
    strength: f32,
    aux: &mut [u8],
) -> bool {
    let (tw, th) = (x1 - x0, y1 - y0);
    if tw == 0 || th == 0 {
        return false;
    }
    let strength = strength.max(0.0);
    let h_opt = |lx: i32, ly: i32| -> Option<f32> {
        if lx < 0 || ly < 0 || lx >= tw as i32 || ly >= th as i32 {
            return None;
        }
        if let Some(rgba) = color_rgba
            && rgba[((ly as u32 * tw + lx as u32) * 4 + 3) as usize] < 128
        {
            return None;
        }
        let s = &src[(((y0 + ly as u32) * width + (x0 + lx as u32)) * 4) as usize..][..4];
        if s[3] < 128 {
            return None;
        }
        Some(s[0].max(s[1]).max(s[2]) as f32 / 255.0)
    };
    let mut wrote = false;
    for ly in 0..th as i32 {
        for lx in 0..tw as i32 {
            let Some(center) = h_opt(lx, ly) else { continue };
            let s = |dx: i32, dy: i32| h_opt(lx + dx, ly + dy).unwrap_or(center);
            let tl = s(-1, -1);
            let tm = s(0, -1);
            let tr = s(1, -1);
            let ml = s(-1, 0);
            let mr = s(1, 0);
            let bl = s(-1, 1);
            let bm = s(0, 1);
            let br = s(1, 1);
            // Sobel gradient scaled by 0.25 so a 0..1 step across 1 px yields slope ~1 at strength 1.
            let dx = ((tr + 2.0 * mr + br) - (tl + 2.0 * ml + bl)) * 0.25;
            let dy = ((bl + 2.0 * bm + br) - (tl + 2.0 * tm + tr)) * 0.25;
            let gx = -dx * strength;
            let gy = -dy * strength;
            let inv = 1.0 / (gx * gx + gy * gy + 1.0).sqrt();
            let nx = gx * inv;
            let ny = gy * inv;
            let out = &mut aux[((ly as u32 * tw + lx as u32) * 4) as usize..][..4];
            out[0] = ((nx * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
            out[1] = ((ny * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
            wrote = true;
        }
    }
    wrote
}

/// Writes the pixels of a data layer or side file (`src`, `width` pixels wide) that lie in
/// the rectangle `x0..x1` by `y0..y1` into `aux`, which holds that rectangle alone. A pixel
/// counts when its alpha is at least a half. Returns whether any did.
fn paint_data(kind: Data, src: &[u8], width: u32, (x0, y0, x1, y1): (u32, u32, u32, u32), aux: &mut [u8]) -> bool {
    let mut painted = false;
    let tw = x1 - x0;
    for y in y0..y1 {
        for x in x0..x1 {
            let s = &src[((y * width + x) * 4) as usize..][..4];
            if s[3] < 128 {
                continue;
            }
            let d = &mut aux[(((y - y0) * tw + (x - x0)) * 4) as usize..][..4];
            match kind {
                Data::Normal => {
                    // Painted maps have green pointing up; the scene buffer has y pointing down.
                    d[0] = s[0];
                    d[1] = (256 - s[1] as u32).min(255) as u8;
                }
                Data::Emissive => d[2] = d[2].max(s[0].max(s[1]).max(s[2])),
                Data::Occluder => d[3] |= 0x80,
                Data::Gloss => {
                    let g7 = ((s[0].max(s[1]).max(s[2]) as u32 * 127 + 127) / 255) as u8;
                    d[3] = (d[3] & 0x80) | (d[3] & 0x7f).max(g7);
                }
                #[cfg(feature = "aseprite")]
                Data::Height => {}
            }
            painted = true;
        }
    }
    painted
}

/// An Aseprite file's data layers, by layer id: those named `normal`, `emissive`, `occluder`,
/// `height` or `gloss`, in any letter case.
#[cfg(feature = "aseprite")]
fn data_layers(ase: &asefile::AsepriteFile) -> Vec<(u32, Data)> {
    ase.layers()
        .filter(|l| l.layer_type() == asefile::LayerType::Image)
        .filter_map(|l| {
            let kind = match l.name().trim().to_ascii_lowercase().as_str() {
                "normal" => Data::Normal,
                "emissive" => Data::Emissive,
                "occluder" => Data::Occluder,
                "height" => Data::Height,
                "gloss" => Data::Gloss,
                _ => return None,
            };
            Some((l.id(), kind))
        })
        .collect()
}

/// One frame trimmed to its visible pixels, ready for the atlas.
pub struct FrameImage {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    /// Normal, emissive and occluder data, when a data layer has something on this frame.
    pub aux: Option<Vec<u8>>,
    /// Relative to the trimmed image.
    pub pivot: (i32, i32),
}

/// A sprite sheet read into memory; nothing has touched the GPU yet.
pub struct Decoded {
    /// The frames, then the nine pieces of each panel.
    pub images: Vec<FrameImage>,
    pub frame_count: usize,
    pub durations_ms: Vec<u32>,
    pub tags: Vec<Tag>,
    pub size: (u32, u32),
    pub slices: Vec<Slice>,
    /// Each panel's name, column widths and row heights; its pieces follow the frames in
    /// `images`, nine to a panel.
    pub panels: Vec<(String, [u32; 3], [u32; 3])>,
    pub events: Vec<(usize, String)>,
    /// Where the frames were in the image they were cut from.
    pub layout: SheetLayout,
}

/// Where a sheet's frames lie in the image they were cut from, for a tool that shows the
/// sheet as it is laid out (the Sheet Editor, SPEC 18.8). An `.aseprite` file's image is its
/// frames stacked top to bottom.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SheetLayout {
    /// The image's width and height.
    pub image: (u32, u32),
    /// Each frame's rectangle in the image: its grid cell, its sidecar `frame` or its canvas.
    pub cells: Vec<Rect>,
    /// Where each frame's trimmed image (its sprite) has its top-left corner in the image.
    pub trimmed: Vec<(i32, i32)>,
    /// Where each untrimmed frame has its top-left corner in the image: its cell's, less a
    /// trimmed sidecar frame's `spriteSourceSize` offset. Pivots and slices are relative to it.
    pub untrimmed: Vec<(i32, i32)>,
    /// Where each frame's pivot, the point that lands on the draw position, is in the image.
    pub pivots: Vec<(i32, i32)>,
}

impl SheetLayout {
    /// The frame whose cell holds the point `at` of the image, the first such.
    pub fn frame_at(&self, at: (f32, f32)) -> Option<usize> {
        self.cells.iter().position(|c| at.0 >= c.x as f32 && at.1 >= c.y as f32 && at.0 < (c.x + c.w) as f32 && at.1 < (c.y + c.h) as f32)
    }
}

impl Decoded {
    /// The sheet, once `images` are in the atlas as `ids`, in the same order.
    pub fn sheet(self, ids: &[Sprite]) -> SpriteSheet {
        let n = self.frame_count;
        let panels = self
            .panels
            .into_iter()
            .enumerate()
            .map(|(k, (name, columns, rows))| (name, Panel { pieces: std::array::from_fn(|i| ids[n + k * 9 + i]), columns, rows }))
            .collect();
        SpriteSheet { frames: ids[..n].to_vec(), durations_ms: self.durations_ms, tags: self.tags, size: self.size, slices: self.slices, panels, events: self.events }
    }
}

/// The `w` by `h` pixels of an image `width` pixels wide (four bytes a pixel) whose top-left
/// is at `x`, `y`; pixels outside `clip` (`x0, y0, x1, y1`, inside the image) are zero.
#[cfg(feature = "aseprite")]
pub(crate) fn cut(src: &[u8], width: u32, (x, y): (i32, i32), (w, h): (u32, u32), (x0, y0, x1, y1): (u32, u32, u32, u32)) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    for row in 0..h as i32 {
        for col in 0..w as i32 {
            let (sx, sy) = (x + col, y + row);
            if sx >= x0 as i32 && sy >= y0 as i32 && sx < x1 as i32 && sy < y1 as i32 {
                let at = ((sy as u32 * width + sx as u32) * 4) as usize;
                let to = ((row * w as i32 + col) * 4) as usize;
                out[to..to + 4].copy_from_slice(&src[at..at + 4]);
            }
        }
    }
    out
}

/// Puts `src` over `dst`; both are straight-alpha RGBA images of the same size.
#[cfg(feature = "aseprite")]
fn blend_over(dst: &mut [u8], src: &[u8]) {
    for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
        let (sa, da) = (s[3] as u32, d[3] as u32);
        if sa == 255 || da == 0 {
            if sa != 0 {
                *d = *s;
            }
            continue;
        }
        let under = da * (255 - sa) / 255;
        let a = sa + under;
        for c in 0..3 {
            d[c] = ((s[c] as u32 * sa + d[c] as u32 * under) / a.max(1)) as u8;
        }
        d[3] = a as u8;
    }
}

/// What the pass over an Aseprite file's bytes found that `asefile` does not give.
#[cfg(feature = "aseprite")]
#[derive(Default)]
#[doc(hidden)]
pub struct AsepriteExtras {
    /// The direction of every tag, in file order.
    pub directions: Vec<AnimDirection>,
    /// The trimmed text of the sprite's own user data (Aseprite's *Sprite Properties*), when
    /// it has some.
    pub sprite_text: Option<String>,
}

/// Reads an Aseprite file, with what `asefile` does not give (`AsepriteExtras`).
#[cfg(feature = "aseprite")]
pub(super) fn read_aseprite(path: &Path) -> Result<(asefile::AsepriteFile, AsepriteExtras), String> {
    let bytes = crate::files::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_aseprite(bytes).map_err(|e| locate(path, e))
}

/// Parses an Aseprite file held in memory, with what `asefile` does not give.
///
/// `asefile` refuses two things Aseprite 1.3 writes, so the bytes are changed first: a tag
/// that plays ping-pong in reverse (direction 3) is handed to it as ping-pong, and the
/// sprite's user data after a new palette chunk (written when a colour of the palette is
/// translucent or named) is handed to it as an ignored chunk. Both are read here instead.
#[cfg(feature = "aseprite")]
#[doc(hidden)]
pub fn parse_aseprite(mut bytes: Vec<u8>) -> Result<(asefile::AsepriteFile, AsepriteExtras), String> {
    let extras = aseprite_extras(&mut bytes);
    let ase = asefile::AsepriteFile::read(&bytes[..]).map_err(|e| e.to_string())?;
    Ok((ase, extras))
}

/// Walks an Aseprite file's chunks for the direction of every tag and the sprite's user data,
/// changing in place what `asefile` would refuse (see `parse_aseprite`). A file too short to
/// walk gives what was found so far; `asefile` then reports what is wrong with it.
#[cfg(feature = "aseprite")]
fn aseprite_extras(bytes: &mut [u8]) -> AsepriteExtras {
    let word = |b: &[u8], at: usize| b.get(at..at + 2).map(|w| u16::from_le_bytes([w[0], w[1]]) as usize);
    let dword = |b: &[u8], at: usize| b.get(at..at + 4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]) as usize);
    let mut out = AsepriteExtras::default();
    let Some(frames) = word(bytes, 6) else { return out };
    let mut at = 128;
    for frame in 0..frames {
        let Some(len) = dword(bytes, at).filter(|&l| l >= 16) else { return out };
        let end = (at + len).min(bytes.len());
        let mut chunk = at + 16;
        let mut before = 0;
        while chunk + 6 <= end {
            let (Some(size), Some(kind)) = (dword(bytes, chunk), word(bytes, chunk + 4)) else { return out };
            if size < 6 {
                return out;
            }
            if kind == 0x2018 {
                // WORD count, 8 reserved; each tag: WORD from, WORD to, BYTE direction, WORD
                // repeat, 6 reserved, 4 colour, then its name (WORD length, bytes).
                let count = word(bytes, chunk + 6).unwrap_or(0);
                let mut t = chunk + 16;
                for _ in 0..count {
                    let Some(&dir) = bytes.get(t + 4) else { return out };
                    out.directions.push(match dir {
                        1 => AnimDirection::Reverse,
                        2 => AnimDirection::PingPong,
                        3 => AnimDirection::PingPongReverse,
                        _ => AnimDirection::Forward,
                    });
                    if dir == 3 {
                        bytes[t + 4] = 2;
                    }
                    let Some(name) = word(bytes, t + 17) else { return out };
                    t += 19 + name;
                }
            }
            // User data right after a palette chunk of the first frame is the sprite's own:
            // DWORD flags, then, with flag 1, its text (WORD length, bytes).
            if kind == 0x2020 && frame == 0 && matches!(before, 0x2019 | 0x0004 | 0x0011) {
                if dword(bytes, chunk + 6).is_some_and(|f| f & 1 != 0)
                    && let Some(n) = word(bytes, chunk + 10)
                    && let Some(text) = bytes.get(chunk + 12..chunk + 12 + n)
                {
                    let text = String::from_utf8_lossy(text).trim().to_string();
                    out.sprite_text = (!text.is_empty()).then_some(text);
                }
                if before == 0x2019 {
                    // A path chunk, which `asefile` skips.
                    bytes[chunk + 4..chunk + 6].copy_from_slice(&0x2017u16.to_le_bytes());
                }
            }
            before = kind;
            chunk += size;
        }
        at += len;
    }
    out
}

/// The trimmed text of a piece of user data, when it has some.
#[cfg(feature = "aseprite")]
fn user_text(data: Option<&asefile::UserData>) -> Option<String> {
    let text = data?.text.as_deref()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Decodes an Aseprite file from disk without touching the GPU.
#[cfg(feature = "aseprite")]
pub fn decode_aseprite(path: &Path, pivot: Pivot) -> Result<Decoded, String> {
    decode_aseprite_with(path, LoadOpts::new(pivot))
}

/// Decodes an Aseprite file from disk with explicit `LoadOpts` (including automatic normals).
#[cfg(feature = "aseprite")]
pub fn decode_aseprite_with(path: &Path, opts: LoadOpts) -> Result<Decoded, String> {
    let (ase, extras) = read_aseprite(path)?;
    Ok(decode_aseprite_parsed(&ase, extras, opts))
}

/// Decodes an Aseprite file held in memory without touching the GPU.
#[cfg(feature = "aseprite")]
pub fn decode_aseprite_bytes(bytes: Vec<u8>, pivot: Pivot) -> Result<Decoded, String> {
    decode_aseprite_bytes_with(bytes, LoadOpts::new(pivot))
}

/// Decodes an Aseprite file held in memory with explicit `LoadOpts`.
#[cfg(feature = "aseprite")]
pub fn decode_aseprite_bytes_with(bytes: Vec<u8>, opts: LoadOpts) -> Result<Decoded, String> {
    let (ase, extras) = parse_aseprite(bytes)?;
    Ok(decode_aseprite_parsed(&ase, extras, opts))
}

/// An Aseprite file as a sheet source: its frames' canvases stacked top to bottom in one
/// image, and its data layers stacked the same way.
#[cfg(feature = "aseprite")]
fn decode_aseprite_parsed(ase: &asefile::AsepriteFile, extras: AsepriteExtras, opts: LoadOpts) -> Decoded {
    let directions = extras.directions;
    let (w, h) = (ase.width() as u32, ase.height() as u32);
    let n = ase.num_frames();

    let data_layers = data_layers(ase);
    // The file's own flattening already skips hidden layers, and it knows every blend mode.
    // Only when a data layer is left visible do the colour layers have to be stacked by hand.
    let stack_by_hand = data_layers.iter().any(|&(id, _)| ase.layer(id).is_visible());
    let frame_bytes = (w * h * 4) as usize;
    let mut image = Vec::with_capacity(frame_bytes * n as usize);
    for i in 0..n {
        if stack_by_hand {
            let start = image.len();
            image.resize(start + frame_bytes, 0);
            for l in ase.layers().filter(|l| l.is_visible() && !data_layers.iter().any(|&(id, _)| id == l.id())) {
                blend_over(&mut image[start..], l.frame(i).image().as_raw());
            }
        } else {
            image.extend_from_slice(ase.frame(i).image().as_raw());
        }
    }
    let mut aux = RawAuxLayers::none(w);
    for &(id, kind) in &data_layers {
        let mut stacked = Vec::with_capacity(frame_bytes * n as usize);
        for i in 0..n {
            stacked.extend_from_slice(ase.layer(id).frame(i).image().as_raw());
        }
        if matches!(kind, Data::Height) {
            aux.height_layers.push(stacked);
        } else {
            aux.paint_layers.push((kind, stacked));
        }
    }

    let frames = (0..n).map(|i| SourceFrame { rect: Rect { x: 0, y: (i * h) as i32, w: w as i32, h: h as i32 }, offset: (0, 0), duration_ms: ase.frame(i).duration() }).collect();
    let tags = (0..ase.num_tags())
        .map(|i| {
            let t = ase.tag(i);
            Tag {
                name: t.name().to_string(),
                from: t.from_frame() as usize,
                to: t.to_frame() as usize,
                direction: directions.get(i as usize).copied().unwrap_or_default(),
                repeat: t.repeat().map_or(0, |r| r.get().min(u16::MAX as u32) as u16),
                event: user_text(t.user_data()),
            }
        })
        .collect();
    // Frame events: every cel's text, on any layer, in layer order.
    let mut events = Vec::new();
    for i in 0..n {
        for l in ase.layers() {
            if let Some(text) = user_text(l.frame(i).user_data()) {
                events.push((i as usize, text));
            }
        }
    }
    let slices = ase
        .slices()
        .iter()
        .map(|sl| SourceSlice {
            name: sl.name.clone(),
            data: user_text(sl.user_data.as_ref()),
            keys: sl
                .keys
                .iter()
                .map(|k| SourceKey {
                    from: k.from_frame as usize,
                    rect: Rect { x: k.origin.0, y: k.origin.1, w: k.size.0 as i32, h: k.size.1 as i32 },
                    center: k.slice9.as_ref().map(|c| Rect { x: c.center_x, y: c.center_y, w: c.center_width as i32, h: c.center_height as i32 }),
                    pivot: k.pivot,
                })
                .collect(),
        })
        .collect();
    sheet::build(SheetSource { image: (w, h * n, image), aux, size: (w, h), frames, tags, slices, events }, opts)
}

/// A PNG, or the first frame of an Aseprite file (`.aseprite` or `.ase`), as RGBA.
pub fn decode_image(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "aseprite" || ext == "ase" {
        #[cfg(feature = "aseprite")]
        {
            let (ase, _) = read_aseprite(path)?;
            let img = ase.frame(0).image();
            Ok((img.width(), img.height(), img.into_raw()))
        }
        #[cfg(not(feature = "aseprite"))]
        {
            Err(format!("{}: Aseprite files cannot be read: the engine was built without its `aseprite` feature", path.display()))
        }
    } else {
        decode_png(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_png(w: u32, h: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(color);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(data).unwrap();
        }
        out
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("voidlith_decode_tests").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn decode_png_bytes_expands_all_color_types_to_rgba() {
        let rgba_bytes = encode_png(2, 1, png::ColorType::Rgba, &[10, 20, 30, 40, 50, 60, 70, 80]);
        assert_eq!(decode_png_bytes(&rgba_bytes).unwrap(), (2, 1, vec![10, 20, 30, 40, 50, 60, 70, 80]));

        let rgb_bytes = encode_png(2, 1, png::ColorType::Rgb, &[1, 2, 3, 4, 5, 6]);
        assert_eq!(decode_png_bytes(&rgb_bytes).unwrap(), (2, 1, vec![1, 2, 3, 255, 4, 5, 6, 255]));

        let gray_bytes = encode_png(2, 1, png::ColorType::Grayscale, &[42, 200]);
        assert_eq!(decode_png_bytes(&gray_bytes).unwrap(), (2, 1, vec![42, 42, 42, 255, 200, 200, 200, 255]));

        let ga_bytes = encode_png(2, 1, png::ColorType::GrayscaleAlpha, &[90, 128, 15, 0]);
        assert_eq!(decode_png_bytes(&ga_bytes).unwrap(), (2, 1, vec![90, 90, 90, 128, 15, 15, 15, 0]));

        assert!(decode_png_bytes(b"not a png").is_err());
    }

    #[test]
    fn side_files_builds_normal_emissive_occluder_paths() {
        let sides = side_files(Path::new("art/hero.png"));
        assert_eq!(
            sides,
            [
                PathBuf::from("art/hero_n.png"),
                PathBuf::from("art/hero_e.png"),
                PathBuf::from("art/hero_o.png"),
                PathBuf::from("art/hero_h.png"),
                PathBuf::from("art/hero_g.png"),
            ]
        );
        for side in &sides {
            assert!(is_aux_side_file(side), "{} should be recognized as an aux side file", side.display());
        }
        assert!(!is_aux_side_file(Path::new("art/hero.png")));
        assert!(!is_aux_side_file(Path::new("art/hero_x.png")));
        assert_eq!(AUX_SIDE_SUFFIXES, ["_n", "_e", "_o", "_h", "_g"]);
    }

    #[test]
    fn decode_lit_png_reads_side_files_and_flips_normal_y() {
        let dir = temp_dir("lit_png");
        let img_path = dir.join("brick.png");
        std::fs::write(&img_path, encode_png(2, 1, png::ColorType::Rgba, &[100, 100, 100, 255, 50, 50, 50, 255])).unwrap();

        let mut files = Vec::new();
        let (w, h, rgba, aux) = decode_lit_png(&img_path, &mut files).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(rgba.len(), 8);
        assert_eq!(aux, None);
        assert_eq!(files, side_files(&img_path));

        std::fs::write(dir.join("brick_n.png"), encode_png(2, 1, png::ColorType::Rgba, &[200, 255, 128, 255, 10, 10, 10, 0])).unwrap();
        std::fs::write(dir.join("brick_e.png"), encode_png(2, 1, png::ColorType::Rgba, &[20, 180, 90, 255, 255, 255, 255, 64])).unwrap();
        std::fs::write(dir.join("brick_o.png"), encode_png(2, 1, png::ColorType::Rgba, &[0, 0, 0, 0, 1, 2, 3, 200])).unwrap();

        let mut files = Vec::new();
        let (_, _, _, aux) = decode_lit_png(&img_path, &mut files).unwrap();
        assert_eq!(aux.unwrap(), vec![200, 1, 180, 0, 128, 128, 0, 128]);

        std::fs::write(dir.join("brick_n.png"), encode_png(1, 1, png::ColorType::Rgba, &[128, 128, 128, 255])).unwrap();
        let err = decode_lit_png(&img_path, &mut Vec::new()).unwrap_err();
        assert!(err.contains("1x1") && err.contains("2x1"), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn workspace_path(rel: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
    }

    #[cfg(feature = "aseprite")]
    #[test]
    fn decode_aseprite_reads_tags_directions_events_and_drives_anim() {
        let decoded = decode_aseprite(&workspace_path("tests/assets/directions.aseprite"), Pivot::TopLeft).unwrap();
        assert_eq!(decoded.frame_count, 6);
        assert_eq!(decoded.durations_ms, vec![100; 6]);
        let ids: Vec<Sprite> = (0..decoded.images.len()).map(|i| Sprite(i as u16)).collect();
        let sheet = decoded.sheet(&ids);

        let tag = |name: &str| sheet.tags.iter().find(|t| t.name == name).unwrap();
        assert_eq!(tag("forward").direction, AnimDirection::Forward);
        assert_eq!(tag("reverse").direction, AnimDirection::Reverse);
        assert_eq!(tag("pingpong").direction, AnimDirection::PingPong);
        assert_eq!(tag("pingpong_reverse").direction, AnimDirection::PingPongReverse);
        assert_eq!((tag("twice_back").repeat, tag("once").repeat), (2, 1));
        assert_eq!(tag("once").event.as_deref(), Some("swing"));
        assert_eq!(sheet.events, vec![(1, "step".to_string()), (2, "hit".to_string())]);

        let mut anim = sheet.tag("pingpong_reverse");
        let mut played = vec![anim.frame];
        for _ in 0..6 {
            anim.tick(&sheet, 100.0);
            played.push(anim.frame);
        }
        assert_eq!(played, [3, 2, 1, 0, 1, 2, 3]);
    }

    #[cfg(feature = "aseprite")]
    #[test]
    fn decode_aseprite_keeps_data_layers_out_of_colour_and_resolves_pivot_slice() {
        let bytes = std::fs::read(workspace_path("tests/assets/data_layers.aseprite")).unwrap();
        let decoded = decode_aseprite_bytes(bytes, Pivot::TopLeft).unwrap();
        assert_eq!(decoded.size, (16, 16));
        assert_eq!(decoded.frame_count, 2);

        let f0 = &decoded.images[0];
        assert_eq!((f0.w, f0.h), (8, 8));
        assert_eq!(f0.pivot, (4, 8));
        for chunk in f0.rgba.chunks_exact(4) {
            assert_eq!(chunk, &[128, 128, 128, 255]);
        }
        let aux = f0.aux.as_ref().expect("frame 0 has data layers");
        assert_eq!(aux[((6 * 8 + 1) * 4 + 2) as usize], 255);
        assert_eq!(aux[((7 * 8 + 2) * 4 + 3) as usize], 128);
        assert!(decoded.images[1].aux.is_none(), "frame 1 has no painted data layers");

        let ids: Vec<Sprite> = (0..decoded.images.len()).map(|i| Sprite(i as u16)).collect();
        let sheet = decoded.sheet(&ids);
        assert_eq!(sheet.hitbox(0), Some(Rect { x: 2, y: -7, w: 5, h: 4 }));
        assert_eq!(sheet.hurtbox(0), Some(Rect { x: -3, y: -8, w: 6, h: 8 }));
    }

    #[cfg(feature = "aseprite")]
    #[test]
    fn decode_aseprite_cuts_nine_slice_panels_and_reads_slice_keys() {
        let decoded = decode_aseprite(&workspace_path("tests/assets/slices.aseprite"), Pivot::TopLeft).unwrap();
        assert_eq!(decoded.frame_count, 4);
        assert_eq!(decoded.panels.len(), 1);
        assert_eq!(decoded.panels[0], ("box".to_string(), [4, 4, 4], [4, 4, 4]));
        assert_eq!(decoded.images.len(), 4 + 9);
        for piece_idx in 0..9 {
            let piece = &decoded.images[4 + piece_idx];
            assert_eq!((piece.w, piece.h), (4, 4));
            assert_eq!(piece.pivot, (0, 0));
            let (col, row) = ((piece_idx % 3) as u8, (piece_idx / 3) as u8);
            assert_eq!(&piece.rgba[..4], &[40 + col * 4 * 16, 40 + row * 4 * 16, 20 + piece_idx as u8 * 25, 255]);
        }

        let ids: Vec<Sprite> = (0..decoded.images.len()).map(|i| Sprite(i as u16)).collect();
        let sheet = decoded.sheet(&ids);
        assert_eq!(sheet.slices.len(), 3);
        let box_key = sheet.slices_named("box").next().unwrap().on(0).unwrap();
        assert_eq!(box_key.center, Some(Rect { x: 4, y: 4, w: 4, h: 4 }));
        let panel = sheet.panel("box").unwrap();
        assert_eq!(panel.columns, [4, 4, 4]);
        assert_eq!(panel.rows, [4, 4, 4]);
        assert_eq!(panel.pieces[0], Sprite(4));
        assert_eq!(panel.pieces[8], Sprite(12));
    }

    #[cfg(feature = "aseprite")]
    #[test]
    fn parse_aseprite_reads_sprite_user_data_after_new_palette_chunk() {
        let bytes = std::fs::read(workspace_path("tests/assets/palette_alpha.aseprite")).unwrap();
        let (_ase, extras) = parse_aseprite(bytes).unwrap();
        let text = extras.sprite_text.expect("palette_alpha has ramp lines in sprite properties");
        assert!(text.contains("ramp"), "{text}");
    }

    #[cfg(feature = "aseprite")]
    #[test]
    fn image_aux_reads_data_layers_from_matching_aseprite_file() {
        let mut files = Vec::new();
        let data_layers = workspace_path("tests/assets/data_layers.aseprite");
        let aux = image_aux(
            Path::new("virtual.png"),
            (16, 16),
            Some(&data_layers),
            &mut files,
        )
        .unwrap()
        .expect("data_layers.aseprite has painted aux data on frame 0");
        assert_eq!(files, vec![data_layers.clone()]);
        // Emissive pixel at (5, 10) in full 16x16 canvas is white (255).
        assert_eq!(aux[((10 * 16 + 5) * 4 + 2) as usize], 255);
        // Occluder row y=11 at x=6 is 128 (bit 7 set, 0 gloss).
        assert_eq!(aux[((11 * 16 + 6) * 4 + 3) as usize], 128);

        let err = image_aux(
            Path::new("wrong.png"),
            (8, 8),
            Some(&data_layers),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(err.contains("16x16") && err.contains("8x8"), "{err}");
    }

    #[test]
    fn decode_image_reads_both_png_and_aseprite_first_frame() {
        let (pw, ph, prgba) = decode_image(&workspace_path("assets/fonts/small.png")).unwrap();
        assert_eq!((pw, ph), (96, 42));
        assert_eq!(prgba.len(), (pw * ph * 4) as usize);

        #[cfg(feature = "aseprite")]
        {
            let (aw, ah, argba) = decode_image(&workspace_path("tests/assets/blob.aseprite")).unwrap();
            assert!(aw > 0 && ah > 0);
            assert_eq!(argba.len(), (aw * ah * 4) as usize);
        }
        #[cfg(not(feature = "aseprite"))]
        {
            let err = decode_image(&workspace_path("tests/assets/blob.aseprite")).unwrap_err();
            assert!(err.contains("aseprite"), "expected feature error, got: {err}");
            let aux_err = image_aux(Path::new("virtual.png"), (16, 16), Some(&workspace_path("tests/assets/data_layers.aseprite")), &mut Vec::new()).unwrap_err();
            assert!(aux_err.contains("aseprite"), "expected feature error, got: {aux_err}");
        }
    }

    #[test]
    fn bevel_generates_symmetric_outward_normals_and_flat_interior() {
        let (w, h) = (12u32, 12u32);
        let rgba = [200u8, 200, 200, 255].repeat((w * h) as usize);
        let mut aux = flat_aux(w, h);
        assert!(generate_bevel_normals(&rgba, w, h, 3, &mut aux));
        let at = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            (aux[i], aux[i + 1])
        };
        let (l, r) = (at(0, 6), at(11, 6));
        let (t, b) = (at(6, 0), at(6, 11));
        assert!(l.0 < 80 && r.0 > 175, "left/right should tilt outward: {l:?} vs {r:?}");
        assert!((l.0 as i32 + r.0 as i32 - 256).abs() <= 2, "horizontal symmetry: {l:?} vs {r:?}");
        assert!(t.1 < 80 && b.1 > 175, "top/bottom should tilt outward: {t:?} vs {b:?}");
        assert!((t.1 as i32 + b.1 as i32 - 256).abs() <= 2, "vertical symmetry: {t:?} vs {b:?}");
        assert_eq!(at(6, 6), (128, 128), "deep interior stays flat");
    }

    #[test]
    fn height_sobel_and_painted_override_and_1_plus_7_aux_alpha_pack() {
        let dir = temp_dir("auto_normals_pack");
        let (w, h) = (8u32, 8u32);
        let img_path = dir.join("tile.png");
        let rgba = [180u8, 180, 180, 255].repeat((w * h) as usize);
        std::fs::write(&img_path, encode_png(w, h, png::ColorType::Rgba, &rgba)).unwrap();
        // Horizontal height ramp: brighter toward the right -> surface tilts left (nx < 128).
        let mut height = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let v = (x * 32).min(255) as u8;
                let i = ((y * w + x) * 4) as usize;
                height[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        std::fs::write(dir.join("tile_h.png"), encode_png(w, h, png::ColorType::Rgba, &height)).unwrap();
        // Paint one pixel of `_n.png` pointing hard right (240, 128) at (4, 4); leave others clear.
        let mut normal_map = vec![0u8; (w * h * 4) as usize];
        let p44 = ((4 * w + 4) * 4) as usize;
        normal_map[p44..p44 + 4].copy_from_slice(&[240, 128, 255, 255]);
        std::fs::write(dir.join("tile_n.png"), encode_png(w, h, png::ColorType::Rgba, &normal_map)).unwrap();
        // Combine occluder + gloss side files on the same pixel (2, 2) and gloss-only on (3, 2).
        let mut occ = vec![0u8; (w * h * 4) as usize];
        let mut gloss = vec![0u8; (w * h * 4) as usize];
        let p22 = ((2 * w + 2) * 4) as usize;
        let p32 = ((2 * w + 3) * 4) as usize;
        occ[p22..p22 + 4].copy_from_slice(&[255, 255, 255, 255]);
        gloss[p22..p22 + 4].copy_from_slice(&[200, 200, 200, 255]);
        gloss[p32..p32 + 4].copy_from_slice(&[255, 255, 255, 255]);
        std::fs::write(dir.join("tile_o.png"), encode_png(w, h, png::ColorType::Rgba, &occ)).unwrap();
        std::fs::write(dir.join("tile_g.png"), encode_png(w, h, png::ColorType::Rgba, &gloss)).unwrap();

        let (_, _, _, aux) = decode_lit_png_with(&img_path, Normals::FromHeight { strength: 2.0 }, &mut Vec::new()).unwrap();
        let aux = aux.unwrap();
        let p34 = ((4 * w + 3) * 4) as usize;
        assert!(aux[p34] < 100, "height ramp tilts left at (3,4): {}", aux[p34]);
        assert_eq!(aux[p44], 240, "painted _n.png overrides height normal at (4,4)");
        assert_eq!(aux[p22 + 3] & 0x80, 0x80, "occluder bit preserved");
        assert!((aux[p22 + 3] & 0x7f) >= 95 && (aux[p22 + 3] & 0x7f) <= 105, "7-bit gloss preserved: {}", aux[p22 + 3] & 0x7f);
        assert_eq!(aux[p32 + 3], 127, "gloss-only full value stays below 128 (not an occluder)");
        assert_eq!(pack_aux_alpha(false, 0.0), 0);
        assert_eq!(pack_aux_alpha(false, 1.0), 127);
        assert_eq!(pack_aux_alpha(true, 0.0), 128);
        assert_eq!(pack_aux_alpha(true, 1.0), 255);
        assert_eq!(Normals::parse("bevel:4").unwrap(), Normals::Bevel(4));
        assert_eq!(Normals::parse("height:1.5").unwrap(), Normals::FromHeight { strength: 1.5 });
        assert!(Normals::parse("bevel:99").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
