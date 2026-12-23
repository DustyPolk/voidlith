//! Pure-CPU RGBA/PNG image diffing, golden-image assertions, blank detection, and region
//! color statistics for headless visual verification. Touches no GPU or `Renderer` state.

use crate::assets::decode_png;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

/// Environment variable that updates golden PNG files in place when set to `"1"` or `"true"`
/// (ASCII case-insensitive) instead of failing [`assert_golden_png`] on mismatch or missing file.
pub const UPDATE_GOLDENS_ENV: &str = "VOIDLITH_UPDATE_GOLDENS";

/// Result of comparing two straight-alpha RGBA images pixel-by-pixel with a per-channel tolerance.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(Serialize, Deserialize))]
pub struct ImageDiff {
    /// Width and height of the actual image.
    pub actual_size: (u32, u32),
    /// Width and height of the expected image.
    pub expected_size: (u32, u32),
    /// Per-channel absolute difference tolerated before a pixel counts as changed.
    pub channel_tolerance: u8,
    /// Total number of pixels in the expected image (`expected_size.0 * expected_size.1`).
    pub total_pixels: u64,
    /// Number of pixels where any RGBA channel differed by strictly more than `channel_tolerance`.
    pub changed_pixels: u64,
    /// Fraction of pixels that changed (`changed_pixels / total_pixels`, or `1.0` on size mismatch).
    pub changed_ratio: f64,
    /// Largest single-channel absolute difference across all compared pixels (`255` on size mismatch).
    pub max_channel_delta: u8,
    /// Mean absolute error across all RGB channels (`0.0..=255.0`, or `255.0` on size mismatch).
    pub mean_abs_error: f64,
    /// First scanline-order pixel `(x, y)` that exceeded `channel_tolerance`, if any.
    pub first_mismatch: Option<(u32, u32)>,
}

impl ImageDiff {
    /// Whether both images have identical width and height.
    pub fn size_matches(&self) -> bool {
        self.actual_size == self.expected_size
    }

    /// Whether dimensions match and zero pixels exceeded `channel_tolerance`.
    pub fn is_match(&self) -> bool {
        self.size_matches() && self.changed_pixels == 0
    }

    /// Whether dimensions match and both `changed_pixels` and `changed_ratio` stay within bounds.
    pub fn within(&self, max_changed_pixels: u64, max_changed_ratio: f64) -> bool {
        self.size_matches() && self.changed_pixels <= max_changed_pixels && self.changed_ratio <= max_changed_ratio
    }
}

impl fmt::Display for ImageDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.size_matches() {
            return write!(
                f,
                "size mismatch: actual {}x{} vs expected {}x{}",
                self.actual_size.0, self.actual_size.1, self.expected_size.0, self.expected_size.1
            );
        }
        write!(
            f,
            "{}/{} pixels changed ({:.3}%), max_channel_delta={}, mae={:.4}, tol={}",
            self.changed_pixels,
            self.total_pixels,
            self.changed_ratio * 100.0,
            self.max_channel_delta,
            self.mean_abs_error,
            self.channel_tolerance,
        )?;
        if let Some((x, y)) = self.first_mismatch {
            write!(f, ", first_mismatch=({x}, {y})")?;
        }
        Ok(())
    }
}

/// Options controlling [`assert_golden_png`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GoldenOptions {
    /// Per-channel absolute difference tolerated before a pixel counts as changed (default `0`).
    pub channel_tolerance: u8,
    /// Optional maximum number of changed pixels allowed. When both this and `max_changed_ratio`
    /// are `None`, zero changed pixels are required.
    pub max_changed_pixels: Option<u64>,
    /// Optional maximum fraction (`0.0..=1.0`) of changed pixels allowed.
    pub max_changed_ratio: Option<f64>,
    /// Optional path to write a visual diff PNG when the assertion fails and dimensions match.
    pub diff_output: Option<PathBuf>,
    /// Explicit override for updating the golden PNG on disk. When `None`, reads
    /// [`UPDATE_GOLDENS_ENV`] (`"1"` or `"true"`).
    pub update_golden: Option<bool>,
}

impl GoldenOptions {
    /// Exact pixel-for-pixel comparison (`channel_tolerance = 0`, zero changed pixels).
    pub fn exact() -> Self {
        Self::default()
    }

    pub fn channel_tolerance(mut self, tolerance: u8) -> Self {
        self.channel_tolerance = tolerance;
        self
    }

    pub fn max_changed_pixels(mut self, count: u64) -> Self {
        self.max_changed_pixels = Some(count);
        self
    }

    pub fn max_changed_ratio(mut self, ratio: f64) -> Self {
        self.max_changed_ratio = Some(ratio);
        self
    }

    pub fn diff_output(mut self, path: impl Into<PathBuf>) -> Self {
        self.diff_output = Some(path.into());
        self
    }

    pub fn update_golden(mut self, update: bool) -> Self {
        self.update_golden = Some(update);
        self
    }

    fn should_update(&self) -> bool {
        self.update_golden.unwrap_or_else(update_goldens_env_enabled)
    }

    fn accepts(&self, diff: &ImageDiff) -> bool {
        if !diff.size_matches() {
            return false;
        }
        match (self.max_changed_pixels, self.max_changed_ratio) {
            (None, None) => diff.changed_pixels == 0,
            (Some(max_px), None) => diff.changed_pixels <= max_px,
            (None, Some(max_ratio)) => diff.changed_ratio <= max_ratio,
            (Some(max_px), Some(max_ratio)) => diff.changed_pixels <= max_px && diff.changed_ratio <= max_ratio,
        }
    }
}

fn update_goldens_env_enabled() -> bool {
    std::env::var(UPDATE_GOLDENS_ENV)
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

/// Axis-aligned pixel rectangle `[x, x + w) × [y, y + h)` in an RGBA image.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "save", derive(Serialize, Deserialize))]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl PixelRect {
    pub const fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }
}

/// Per-channel RGBA summary statistics over a rectangular region.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(Serialize, Deserialize))]
pub struct RegionStats {
    /// Number of pixels sampled in the region.
    pub pixel_count: u64,
    /// Per-channel minimum `[r, g, b, a]`.
    pub min_rgba: [u8; 4],
    /// Per-channel maximum `[r, g, b, a]`.
    pub max_rgba: [u8; 4],
    /// Per-channel arithmetic mean `[r, g, b, a]` in `0.0..=255.0`.
    pub mean_rgba: [f64; 4],
    /// Whether every pixel in the region has identical RGBA values.
    pub uniform: bool,
}

/// Inclusive per-channel RGBA bounds `[min, max]` for region color assertions.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "save", derive(Serialize, Deserialize))]
pub struct ColorBounds {
    pub min: [u8; 4],
    pub max: [u8; 4],
}

impl ColorBounds {
    /// Bounds over all four RGBA channels (inclusive).
    pub const fn rgba(min: [u8; 4], max: [u8; 4]) -> Self {
        Self { min, max }
    }

    /// Bounds over RGB channels (inclusive), accepting any alpha `0..=255`.
    pub const fn rgb(min: [u8; 3], max: [u8; 3]) -> Self {
        Self {
            min: [min[0], min[1], min[2], 0],
            max: [max[0], max[1], max[2], 255],
        }
    }

    /// Whether a single pixel falls within `[min, max]` on every channel.
    pub fn contains(&self, px: [u8; 4]) -> bool {
        (0..4).all(|c| px[c] >= self.min[c] && px[c] <= self.max[c])
    }

    /// Whether a per-channel mean falls within `[min, max]` on every channel.
    pub fn contains_mean(&self, mean: [f64; 4]) -> bool {
        (0..4).all(|c| mean[c] >= self.min[c] as f64 && mean[c] <= self.max[c] as f64)
    }
}

/// Writes straight-alpha RGBA8 pixels to a PNG file, creating parent directories if needed.
pub fn save_png(path: impl AsRef<Path>, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.as_ref().parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let file = std::fs::File::create(path.as_ref()).map_err(|e| format!("{}: {e}", path.as_ref().display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgba).map_err(|e| e.to_string())
}

/// Swizzles a packed BGRA8 pixel buffer into RGBA8 in place (for swapchain/BGRA surface readback).
pub fn bgra_to_rgba_in_place(px: &mut [u8]) {
    for chunk in px.chunks_exact_mut(4) {
        chunk.swap(0, 2);
    }
}

fn check_rgba_len(label: &str, w: u32, h: u32, rgba: &[u8]) {
    let expected = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4)).expect("image byte size overflow");
    assert_eq!(rgba.len(), expected, "{label}: RGBA buffer length {} does not match {w}x{h}x4 ({expected})", rgba.len());
}

/// Compares two straight-alpha RGBA buffers (`actual` vs `expected`) with per-channel `channel_tolerance`.
///
/// A pixel counts as changed when any of its R, G, B, or A channels differs by strictly more than
/// `channel_tolerance`. If `actual_size != expected_size`, returns a size-mismatch [`ImageDiff`]
/// with `changed_pixels == total_pixels`, `changed_ratio == 1.0`, and `max_channel_delta == 255`.
pub fn diff_rgba(actual_size: (u32, u32), actual_rgba: &[u8], expected_size: (u32, u32), expected_rgba: &[u8], channel_tolerance: u8) -> ImageDiff {
    check_rgba_len("actual", actual_size.0, actual_size.1, actual_rgba);
    check_rgba_len("expected", expected_size.0, expected_size.1, expected_rgba);
    let total_pixels = (expected_size.0 as u64) * (expected_size.1 as u64);
    if actual_size != expected_size {
        return ImageDiff {
            actual_size,
            expected_size,
            channel_tolerance,
            total_pixels,
            changed_pixels: total_pixels,
            changed_ratio: 1.0,
            max_channel_delta: 255,
            mean_abs_error: 255.0,
            first_mismatch: None,
        };
    }
    if total_pixels == 0 {
        return ImageDiff {
            actual_size,
            expected_size,
            channel_tolerance,
            total_pixels: 0,
            changed_pixels: 0,
            changed_ratio: 0.0,
            max_channel_delta: 0,
            mean_abs_error: 0.0,
            first_mismatch: None,
        };
    }

    let w = expected_size.0;
    let mut changed_pixels = 0u64;
    let mut max_channel_delta = 0u8;
    let mut rgb_abs_sum = 0u64;
    let mut first_mismatch = None;

    for (idx, (a, e)) in actual_rgba.chunks_exact(4).zip(expected_rgba.chunks_exact(4)).enumerate() {
        let dr = a[0].abs_diff(e[0]);
        let dg = a[1].abs_diff(e[1]);
        let db = a[2].abs_diff(e[2]);
        let da = a[3].abs_diff(e[3]);
        rgb_abs_sum += dr as u64 + dg as u64 + db as u64;
        let px_max = dr.max(dg).max(db).max(da);
        if px_max > max_channel_delta {
            max_channel_delta = px_max;
        }
        if px_max > channel_tolerance {
            changed_pixels += 1;
            if first_mismatch.is_none() {
                let i = idx as u32;
                first_mismatch = Some((i % w, i / w));
            }
        }
    }

    ImageDiff {
        actual_size,
        expected_size,
        channel_tolerance,
        total_pixels,
        changed_pixels,
        changed_ratio: changed_pixels as f64 / total_pixels as f64,
        max_channel_delta,
        mean_abs_error: rgb_abs_sum as f64 / (total_pixels as f64 * 3.0),
        first_mismatch,
    }
}

/// Builds a visual diff RGBA image highlighting pixels that differ by strictly more than
/// `channel_tolerance` in bright red/magenta over a dimmed grayscale copy of `actual_rgba`.
/// Returns `None` if `actual_size != expected_size`.
pub fn diff_rgba_image(actual_size: (u32, u32), actual_rgba: &[u8], expected_size: (u32, u32), expected_rgba: &[u8], channel_tolerance: u8) -> Option<(u32, u32, Vec<u8>)> {
    check_rgba_len("actual", actual_size.0, actual_size.1, actual_rgba);
    check_rgba_len("expected", expected_size.0, expected_size.1, expected_rgba);
    if actual_size != expected_size {
        return None;
    }
    let mut out = Vec::with_capacity(actual_rgba.len());
    for (a, e) in actual_rgba.chunks_exact(4).zip(expected_rgba.chunks_exact(4)) {
        let px_max = a[0].abs_diff(e[0]).max(a[1].abs_diff(e[1])).max(a[2].abs_diff(e[2])).max(a[3].abs_diff(e[3]));
        if px_max > channel_tolerance {
            let blue = px_max.saturating_div(2);
            out.extend_from_slice(&[255, 0, blue, 255]);
        } else {
            let luma = ((a[0] as u32 * 77 + a[1] as u32 * 150 + a[2] as u32 * 29) >> 8) as u8;
            let dim = luma / 3;
            out.extend_from_slice(&[dim, dim, dim, 255]);
        }
    }
    Some((actual_size.0, actual_size.1, out))
}

/// Decodes two PNG files on disk and compares them with per-channel `channel_tolerance`.
pub fn diff_png(actual_path: impl AsRef<Path>, expected_path: impl AsRef<Path>, channel_tolerance: u8) -> Result<ImageDiff, String> {
    let (aw, ah, actual) = decode_png(actual_path.as_ref())?;
    let (ew, eh, expected) = decode_png(expected_path.as_ref())?;
    Ok(diff_rgba((aw, ah), &actual, (ew, eh), &expected, channel_tolerance))
}

/// Compares an RGBA image `(w, h, rgba)` against a golden PNG file on disk.
///
/// When golden update mode is active (`opts.update_golden == Some(true)`, or `None` while
/// [`UPDATE_GOLDENS_ENV`] is `"1"` / `"true"`), writes the image to `golden_path` and returns an
/// exact-match [`ImageDiff`]. Otherwise compares against the golden PNG; on failure, writes a
/// visual diff PNG to `opts.diff_output` (when set and dimensions match) and returns a
/// descriptive error.
pub fn assert_golden_png(golden_path: impl AsRef<Path>, w: u32, h: u32, rgba: &[u8], opts: &GoldenOptions) -> Result<ImageDiff, String> {
    check_rgba_len("actual", w, h, rgba);
    let path = golden_path.as_ref();
    if opts.should_update() {
        save_png(path, w, h, rgba)?;
        return Ok(ImageDiff {
            actual_size: (w, h),
            expected_size: (w, h),
            channel_tolerance: opts.channel_tolerance,
            total_pixels: (w as u64) * (h as u64),
            changed_pixels: 0,
            changed_ratio: 0.0,
            max_channel_delta: 0,
            mean_abs_error: 0.0,
            first_mismatch: None,
        });
    }
    if !path.exists() {
        return Err(format!("golden PNG {} does not exist (re-run with {UPDATE_GOLDENS_ENV}=1 to create it)", path.display()));
    }
    let (ew, eh, expected) = decode_png(path)?;
    let diff = diff_rgba((w, h), rgba, (ew, eh), &expected, opts.channel_tolerance);
    if opts.accepts(&diff) {
        return Ok(diff);
    }
    let mut msg = format!("golden PNG {} mismatch: {diff}", path.display());
    if let Some(diff_path) = &opts.diff_output
        && let Some((dw, dh, diff_px)) = diff_rgba_image((w, h), rgba, (ew, eh), &expected, opts.channel_tolerance)
    {
        save_png(diff_path, dw, dh, &diff_px)?;
        msg.push_str(&format!(" (diff image written to {})", diff_path.display()));
    }
    Err(msg)
}

/// Returns `true` if the image is empty (`w == 0 || h == 0`) or every pixel has the exact same RGBA color.
pub fn is_blank(w: u32, h: u32, rgba: &[u8]) -> bool {
    check_rgba_len("image", w, h, rgba);
    let Some(first) = rgba.get(0..4) else {
        return true;
    };
    rgba.chunks_exact(4).all(|px| px == first)
}

/// Returns `Err` if the image is empty or completely uniform (blank).
pub fn assert_not_blank(w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    check_rgba_len("image", w, h, rgba);
    if w == 0 || h == 0 {
        return Err(format!("image {w}x{h} is empty"));
    }
    if is_blank(w, h, rgba) {
        return Err(format!("image {w}x{h} is blank (uniform RGBA [{}, {}, {}, {}])", rgba[0], rgba[1], rgba[2], rgba[3]));
    }
    Ok(())
}

/// Computes per-channel min, max, mean, and uniformity over `region` inside a `(w, h)` RGBA image.
pub fn region_stats(w: u32, h: u32, rgba: &[u8], region: PixelRect) -> Result<RegionStats, String> {
    check_rgba_len("image", w, h, rgba);
    if region.w == 0 || region.h == 0 {
        return Err(format!("region ({}, {}, {}x{}) is empty", region.x, region.y, region.w, region.h));
    }
    let x_end = region.x.checked_add(region.w).ok_or_else(|| "region x+w overflow".to_string())?;
    let y_end = region.y.checked_add(region.h).ok_or_else(|| "region y+h overflow".to_string())?;
    if x_end > w || y_end > h {
        return Err(format!("region ({}, {}, {}x{}) exceeds image bounds {w}x{h}", region.x, region.y, region.w, region.h));
    }

    let first_idx = ((region.y * w + region.x) * 4) as usize;
    let first = [rgba[first_idx], rgba[first_idx + 1], rgba[first_idx + 2], rgba[first_idx + 3]];
    let mut min_rgba = [255u8; 4];
    let mut max_rgba = [0u8; 4];
    let mut sums = [0u64; 4];
    let mut uniform = true;

    for y in region.y..y_end {
        let row = (y * w) as usize;
        for x in region.x..x_end {
            let i = (row + x as usize) * 4;
            let px = [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]];
            if px != first {
                uniform = false;
            }
            for c in 0..4 {
                min_rgba[c] = min_rgba[c].min(px[c]);
                max_rgba[c] = max_rgba[c].max(px[c]);
                sums[c] += px[c] as u64;
            }
        }
    }

    let pixel_count = (region.w as u64) * (region.h as u64);
    let mean_rgba = [
        sums[0] as f64 / pixel_count as f64,
        sums[1] as f64 / pixel_count as f64,
        sums[2] as f64 / pixel_count as f64,
        sums[3] as f64 / pixel_count as f64,
    ];
    Ok(RegionStats {
        pixel_count,
        min_rgba,
        max_rgba,
        mean_rgba,
        uniform,
    })
}

/// Asserts that EVERY pixel in `region` falls within `bounds` (`min_rgba >= bounds.min` and `max_rgba <= bounds.max`).
pub fn assert_region_color_bounds(w: u32, h: u32, rgba: &[u8], region: PixelRect, bounds: ColorBounds) -> Result<RegionStats, String> {
    let stats = region_stats(w, h, rgba, region)?;
    if bounds.contains(stats.min_rgba) && bounds.contains(stats.max_rgba) {
        Ok(stats)
    } else {
        Err(format!(
            "region ({}, {}, {}x{}) pixel range {:?}..={:?} outside bounds {:?}..={:?}",
            region.x, region.y, region.w, region.h, stats.min_rgba, stats.max_rgba, bounds.min, bounds.max
        ))
    }
}

/// Asserts that the arithmetic mean RGBA color of `region` falls within `bounds`.
pub fn assert_region_mean_color(w: u32, h: u32, rgba: &[u8], region: PixelRect, bounds: ColorBounds) -> Result<RegionStats, String> {
    let stats = region_stats(w, h, rgba, region)?;
    if bounds.contains_mean(stats.mean_rgba) {
        Ok(stats)
    } else {
        Err(format!(
            "region ({}, {}, {}x{}) mean RGBA [{:.2}, {:.2}, {:.2}, {:.2}] outside bounds {:?}..={:?}",
            region.x, region.y, region.w, region.h, stats.mean_rgba[0], stats.mean_rgba[1], stats.mean_rgba[2], stats.mean_rgba[3], bounds.min, bounds.max
        ))
    }
}
