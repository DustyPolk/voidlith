//! Pure-CPU PNG writing and sprite sheet strip/grid packing.

use super::anim::Rect;
use super::decode::decode_png;
use super::grid::Grid;
use std::path::Path;

/// One RGBA frame to pack into a sprite sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl PackFrame {
    /// Creates a validated RGBA frame (`width > 0`, `height > 0`, `rgba.len() == width * height * 4`).
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, String> {
        validate_rgba(width, height, &rgba)?;
        Ok(Self { width, height, rgba })
    }
}

/// Options controlling how frames are laid out by [`pack_sheet`] and [`pack_png_strip`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct PackOpts {
    /// Columns in the packed grid; `None` lays all frames out in one horizontal strip.
    pub columns: Option<u32>,
    /// Transparent border margin in pixels around the outer edges of the packed sheet.
    pub margin: u32,
    /// Transparent gap in pixels between adjacent cells.
    pub spacing: u32,
}

impl PackOpts {
    /// Packs frames into a single horizontal strip with no margin or spacing.
    pub fn strip() -> Self {
        Self::default()
    }

    /// Sets the number of columns for a grid layout (must be at least 1).
    pub fn columns(mut self, columns: u32) -> Self {
        self.columns = Some(columns);
        self
    }

    /// Sets the outer border margin in pixels.
    pub fn margin(mut self, margin: u32) -> Self {
        self.margin = margin;
        self
    }

    /// Sets the spacing in pixels between adjacent cells.
    pub fn spacing(mut self, spacing: u32) -> Self {
        self.spacing = spacing;
        self
    }
}

/// Packed sprite sheet RGBA image and its per-frame layout metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedSheet {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub frame_size: (u32, u32),
    pub columns: u32,
    pub rows: u32,
    pub grid: Grid,
    pub frames: Vec<Rect>,
}

impl PackedSheet {
    /// Encodes the packed RGBA buffer into PNG bytes in memory.
    pub fn encode_png(&self) -> Result<Vec<u8>, String> {
        encode_png(self.width, self.height, &self.rgba)
    }

    /// Writes the packed RGBA buffer as an RGBA8 PNG file at `path`.
    pub fn write_png(&self, path: &Path) -> Result<(), String> {
        write_png(path, self.width, self.height, &self.rgba)
    }
}

fn validate_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err(format!("image dimensions {width}x{height} must be non-zero"));
    }
    let expected = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4)).ok_or_else(|| format!("image dimensions {width}x{height} overflow buffer size"))?;
    if rgba.len() != expected {
        return Err(format!("expected {expected} RGBA bytes for {width}x{height}, got {}", rgba.len()));
    }
    Ok(())
}

/// Encodes straight-alpha RGBA pixels (`width * height * 4` bytes) into PNG bytes.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    validate_rgba(width, height, rgba)?;
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| format!("PNG header: {e}"))?;
        writer.write_image_data(rgba).map_err(|e| format!("PNG write: {e}"))?;
    }
    Ok(out)
}

/// Validates and writes straight-alpha RGBA pixels as an RGBA8 PNG file at `path`,
/// creating parent directories if needed. Refuses invalid dimensions or buffer length
/// without creating or modifying `path` or any missing parent directories.
pub fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let bytes = encode_png(width, height, rgba)?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Packs in-memory RGBA frames into a horizontal strip or multi-column grid.
pub fn pack_sheet(frames: &[PackFrame], opts: PackOpts) -> Result<PackedSheet, String> {
    if frames.is_empty() {
        return Err("cannot pack zero frames into a sprite sheet".into());
    }
    let mut frame_w = 0u32;
    let mut frame_h = 0u32;
    for (i, f) in frames.iter().enumerate() {
        validate_rgba(f.width, f.height, &f.rgba).map_err(|e| format!("frame {i}: {e}"))?;
        frame_w = frame_w.max(f.width);
        frame_h = frame_h.max(f.height);
    }
    let n = u32::try_from(frames.len()).map_err(|_| "too many frames to pack".to_string())?;
    let columns = match opts.columns {
        Some(0) => return Err("pack columns must be at least 1".into()),
        Some(c) => c,
        None => n,
    };
    let rows = n.div_ceil(columns);
    let span = |count: u32, cell: u32| -> Result<u32, String> {
        let margins = opts.margin.checked_mul(2).ok_or("packed sheet dimensions overflow")?;
        let cells = count.checked_mul(cell).ok_or("packed sheet dimensions overflow")?;
        let gaps = count.saturating_sub(1).checked_mul(opts.spacing).ok_or("packed sheet dimensions overflow")?;
        margins.checked_add(cells).and_then(|v| v.checked_add(gaps)).ok_or_else(|| "packed sheet dimensions overflow".into())
    };
    let width = span(columns, frame_w)?;
    let height = span(rows, frame_h)?;
    let total_bytes = (width as usize).checked_mul(height as usize).and_then(|v| v.checked_mul(4)).ok_or("packed sheet buffer overflows")?;
    let mut rgba = vec![0u8; total_bytes];
    let mut rects = Vec::with_capacity(frames.len());
    for (i, f) in frames.iter().enumerate() {
        let idx = i as u32;
        let col = idx % columns;
        let row = idx / columns;
        let dst_x = opts.margin + col * (frame_w + opts.spacing);
        let dst_y = opts.margin + row * (frame_h + opts.spacing);
        for y in 0..f.height {
            let src_row = (y * f.width * 4) as usize;
            let dst_row = (((dst_y + y) * width + dst_x) * 4) as usize;
            let len = (f.width * 4) as usize;
            rgba[dst_row..dst_row + len].copy_from_slice(&f.rgba[src_row..src_row + len]);
        }
        rects.push(Rect {
            x: dst_x as i32,
            y: dst_y as i32,
            w: frame_w as i32,
            h: frame_h as i32,
        });
    }
    Ok(PackedSheet {
        width,
        height,
        rgba,
        frame_size: (frame_w, frame_h),
        columns,
        rows,
        grid: Grid::new(frame_w, frame_h).margin(opts.margin).spacing(opts.spacing),
        frames: rects,
    })
}

/// Decodes PNG files from `paths` and packs them into a horizontal strip or grid.
pub fn pack_png_strip<P: AsRef<Path>>(paths: &[P], opts: PackOpts) -> Result<PackedSheet, String> {
    if paths.is_empty() {
        return Err("cannot pack zero PNG files into a sprite sheet".into());
    }
    let mut frames = Vec::with_capacity(paths.len());
    for path in paths {
        let (w, h, rgba) = decode_png(path.as_ref())?;
        frames.push(PackFrame::new(w, h, rgba)?);
    }
    pack_sheet(&frames, opts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::decode::{decode_png, decode_png_bytes};
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("voidlith_pack_tests").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn solid_frame(w: u32, h: u32, rgba: [u8; 4]) -> PackFrame {
        PackFrame::new(w, h, rgba.repeat((w * h) as usize)).unwrap()
    }

    fn px(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn pack_sheet_packs_horizontal_strip_with_exact_pixels_and_rects() {
        let red = [220, 40, 40, 255];
        let green = [40, 220, 40, 255];
        let blue = [40, 40, 220, 255];
        let frames = [solid_frame(4, 3, red), solid_frame(4, 3, green), solid_frame(4, 3, blue)];

        let packed = pack_sheet(&frames, PackOpts::strip()).unwrap();
        assert_eq!((packed.width, packed.height), (12, 3));
        assert_eq!(packed.frame_size, (4, 3));
        assert_eq!((packed.columns, packed.rows), (3, 1));
        assert_eq!(packed.grid, Grid::new(4, 3));
        assert_eq!(
            packed.frames,
            vec![
                Rect { x: 0, y: 0, w: 4, h: 3 },
                Rect { x: 4, y: 0, w: 4, h: 3 },
                Rect { x: 8, y: 0, w: 4, h: 3 },
            ]
        );
        assert_eq!(px(&packed.rgba, packed.width, 0, 0), red);
        assert_eq!(px(&packed.rgba, packed.width, 3, 2), red);
        assert_eq!(px(&packed.rgba, packed.width, 4, 0), green);
        assert_eq!(px(&packed.rgba, packed.width, 8, 2), blue);

        let png_bytes = packed.encode_png().unwrap();
        let (dw, dh, drgba) = decode_png_bytes(&png_bytes).unwrap();
        assert_eq!((dw, dh), (12, 3));
        assert_eq!(drgba, packed.rgba);
    }

    #[test]
    fn pack_sheet_packs_grid_with_margin_and_spacing_leaving_gaps_transparent() {
        let colors = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 0, 255], [255, 0, 255, 255]];
        let frames: Vec<PackFrame> = colors.iter().map(|&c| solid_frame(4, 3, c)).collect();

        let packed = pack_sheet(&frames, PackOpts::strip().columns(2).margin(1).spacing(2)).unwrap();
        // Width: 1 + 4 + 2 + 4 + 1 = 12. Height: 1 + 3 + 2 + 3 + 2 + 3 + 1 = 15.
        assert_eq!((packed.width, packed.height), (12, 15));
        assert_eq!((packed.columns, packed.rows), (2, 3));
        assert_eq!(packed.grid, Grid::new(4, 3).margin(1).spacing(2));
        assert_eq!(
            packed.frames,
            vec![
                Rect { x: 1, y: 1, w: 4, h: 3 },
                Rect { x: 7, y: 1, w: 4, h: 3 },
                Rect { x: 1, y: 6, w: 4, h: 3 },
                Rect { x: 7, y: 6, w: 4, h: 3 },
                Rect { x: 1, y: 11, w: 4, h: 3 },
            ]
        );
        // Margin & spacing pixels are transparent.
        assert_eq!(px(&packed.rgba, packed.width, 0, 0), [0, 0, 0, 0]);
        assert_eq!(px(&packed.rgba, packed.width, 5, 1), [0, 0, 0, 0]);
        assert_eq!(px(&packed.rgba, packed.width, 1, 4), [0, 0, 0, 0]);
        // Unused trailing cell (col 1, row 2) is transparent.
        assert_eq!(px(&packed.rgba, packed.width, 7, 11), [0, 0, 0, 0]);
        // Frame 4 landed at (1, 11).
        assert_eq!(px(&packed.rgba, packed.width, 1, 11), colors[4]);
    }

    #[test]
    fn pack_png_strip_reads_png_files_and_writes_packed_png() {
        let dir = scratch("png_strip");
        let f0 = dir.join("f0.png");
        let f1 = dir.join("f1.png");
        write_png(&f0, 2, 2, &[10, 20, 30, 255].repeat(4)).unwrap();
        write_png(&f1, 2, 2, &[40, 50, 60, 255].repeat(4)).unwrap();

        let packed = pack_png_strip(&[&f0, &f1], PackOpts::strip()).unwrap();
        let out = dir.join("strip.png");
        packed.write_png(&out).unwrap();
        let (w, h, rgba) = decode_png(&out).unwrap();
        assert_eq!((w, h), (4, 2));
        assert_eq!(px(&rgba, w, 0, 0), [10, 20, 30, 255]);
        assert_eq!(px(&rgba, w, 2, 1), [40, 50, 60, 255]);
    }

    #[test]
    fn pack_and_write_refuse_empty_zero_sized_and_mismatched_inputs_without_writing() {
        let dir = scratch("refuse");
        assert!(PackFrame::new(0, 4, vec![]).is_err());
        assert!(PackFrame::new(4, 0, vec![]).is_err());
        assert!(PackFrame::new(2, 2, vec![0; 12]).is_err());
        assert!(pack_sheet(&[], PackOpts::strip()).is_err());
        let empty_paths: [&Path; 0] = [];
        assert!(pack_png_strip(&empty_paths, PackOpts::strip()).is_err());

        let zero_frame = PackFrame { width: 0, height: 4, rgba: vec![] };
        assert!(pack_sheet(&[zero_frame], PackOpts::strip()).is_err());

        let valid = solid_frame(4, 4, [255, 0, 0, 255]);
        assert!(pack_sheet(&[valid], PackOpts::strip().columns(0)).is_err());

        let bad_png = dir.join("never_written.png");
        assert!(write_png(&bad_png, 0, 4, &[]).is_err());
        assert!(write_png(&bad_png, 2, 2, &[0; 8]).is_err());
        assert!(!bad_png.exists(), "refused write must not touch disk");

        // Refused write into a non-existent nested directory must not create parent dirs either.
        let never_dir = dir.join("never_created_parent");
        assert!(write_png(&never_dir.join("bad.png"), 0, 2, &[]).is_err());
        assert!(!never_dir.exists(), "refused write must not create parent directories");

        // Valid write into a missing nested directory creates parent dirs cleanly.
        let nested = dir.join("a").join("b").join("ok.png");
        write_png(&nested, 2, 2, &[10, 20, 30, 255].repeat(4)).unwrap();
        let (w, h, rgba) = decode_png(&nested).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(px(&rgba, w, 0, 0), [10, 20, 30, 255]);
    }
}
