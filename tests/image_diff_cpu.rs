//! Pure-CPU tests for image diffing, golden PNG assertions, blank detection, and region color stats.
//! Runs with zero GPU dependency (`VOIDLITH_NO_GPU=1`).

use voidlith::headless::{
    ColorBounds, GoldenOptions, PixelRect, UPDATE_GOLDENS_ENV, assert_golden_png, assert_not_blank, assert_region_color_bounds, assert_region_mean_color, bgra_to_rgba_in_place, diff_png, diff_rgba,
    diff_rgba_image, is_blank, region_stats, save_png,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

fn temp_dir(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voidlith_image_diff_{}_{}_{}", std::process::id(), name, n));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn solid_rgba(w: u32, h: u32, px: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        out.extend_from_slice(&px);
    }
    out
}

fn set_px(rgba: &mut [u8], w: u32, x: u32, y: u32, px: [u8; 4]) {
    let i = ((y * w + x) * 4) as usize;
    rgba[i..i + 4].copy_from_slice(&px);
}

#[test]
fn diff_rgba_reports_exact_match_and_channel_deltas() {
    let expected = solid_rgba(4, 4, [100, 120, 140, 255]);
    let mut actual = expected.clone();

    let exact = diff_rgba((4, 4), &actual, (4, 4), &expected, 0);
    assert!(exact.size_matches());
    assert!(exact.is_match());
    assert_eq!(exact.total_pixels, 16);
    assert_eq!(exact.changed_pixels, 0);
    assert_eq!(exact.changed_ratio, 0.0);
    assert_eq!(exact.max_channel_delta, 0);
    assert_eq!(exact.mean_abs_error, 0.0);
    assert_eq!(exact.first_mismatch, None);

    // Modify two pixels: (2, 1) by +3 in R, and (0, 3) by -10 in G.
    set_px(&mut actual, 4, 2, 1, [103, 120, 140, 255]);
    set_px(&mut actual, 4, 0, 3, [100, 110, 140, 255]);

    // Zero tolerance sees both changed pixels; first mismatch is scanline-first (2, 1).
    let d0 = diff_rgba((4, 4), &actual, (4, 4), &expected, 0);
    assert!(!d0.is_match());
    assert_eq!(d0.changed_pixels, 2);
    assert!((d0.changed_ratio - 2.0 / 16.0).abs() < 1e-9);
    assert_eq!(d0.max_channel_delta, 10);
    // MAE across RGB channels: (3 + 10) / (16 * 3) = 13 / 48.
    assert!((d0.mean_abs_error - 13.0 / 48.0).abs() < 1e-9);
    assert_eq!(d0.first_mismatch, Some((2, 1)));
    assert!(d0.within(2, 0.15));
    assert!(!d0.within(1, 0.15));

    // Tolerance 3 ignores (2, 1) (delta == 3) and flags only (0, 3) (delta == 10).
    let d3 = diff_rgba((4, 4), &actual, (4, 4), &expected, 3);
    assert!(!d3.is_match());
    assert_eq!(d3.changed_pixels, 1);
    assert_eq!(d3.first_mismatch, Some((0, 3)));
    assert_eq!(d3.max_channel_delta, 10);

    // Tolerance 10 accepts both pixels.
    let d10 = diff_rgba((4, 4), &actual, (4, 4), &expected, 10);
    assert!(d10.is_match());
    assert_eq!(d10.changed_pixels, 0);
    assert_eq!(d10.first_mismatch, None);
    assert_eq!(d10.max_channel_delta, 10);
}

#[test]
fn diff_rgba_detects_alpha_and_dimension_mismatch() {
    let expected = solid_rgba(2, 2, [10, 20, 30, 255]);
    let mut alpha_diff = expected.clone();
    set_px(&mut alpha_diff, 2, 1, 0, [10, 20, 30, 200]);

    let da = diff_rgba((2, 2), &alpha_diff, (2, 2), &expected, 0);
    assert!(!da.is_match());
    assert_eq!(da.changed_pixels, 1);
    assert_eq!(da.max_channel_delta, 55);
    assert_eq!(da.first_mismatch, Some((1, 0)));

    let other_size = solid_rgba(3, 2, [10, 20, 30, 255]);
    let ds = diff_rgba((3, 2), &other_size, (2, 2), &expected, 255);
    assert!(!ds.size_matches());
    assert!(!ds.is_match());
    assert_eq!(ds.changed_pixels, 4);
    assert_eq!(ds.changed_ratio, 1.0);
    assert_eq!(ds.max_channel_delta, 255);
    assert!(format!("{ds}").contains("3x2"));
    assert!(format!("{ds}").contains("2x2"));
}

#[test]
fn diff_rgba_image_highlights_mismatches_and_dims_unchanged_pixels() {
    let expected = solid_rgba(4, 2, [40, 80, 120, 255]);
    let mut actual = expected.clone();
    set_px(&mut actual, 4, 1, 1, [200, 80, 120, 255]);

    let (w, h, diff_px) = diff_rgba_image((4, 2), &actual, (4, 2), &expected, 0).expect("matching size");
    assert_eq!((w, h), (4, 2));
    // Unchanged pixel (0, 0) is dimmed grayscale (R == G == B < 128).
    let p0 = &diff_px[0..4];
    assert_eq!(p0[0], p0[1]);
    assert_eq!(p0[1], p0[2]);
    assert!(p0[0] < 100);
    assert_eq!(p0[3], 255);
    // Changed pixel (1, 1) is highlighted strongly in red/magenta (R > 200, G == 0).
    let i = ((1 * 4 + 1) * 4) as usize;
    assert!(diff_px[i] > 200);
    assert_eq!(diff_px[i + 1], 0);
    assert_eq!(diff_px[i + 3], 255);

    // Mismatched dimensions return None.
    assert!(diff_rgba_image((2, 2), &solid_rgba(2, 2, [0; 4]), (4, 2), &expected, 0).is_none());
}

#[test]
fn diff_png_and_assert_golden_png_cover_match_mismatch_diff_export_and_update() {
    let dir = temp_dir("golden");
    let golden = dir.join("scene.png");
    let other = dir.join("other.png");
    let diff_out = dir.join("diffs/scene_diff.png");

    let mut base = solid_rgba(8, 8, [20, 40, 60, 255]);
    set_px(&mut base, 8, 3, 4, [240, 180, 30, 255]);
    save_png(&golden, 8, 8, &base).unwrap();

    // Exact match passes and does not write diff PNG.
    let ok = assert_golden_png(&golden, 8, 8, &base, &GoldenOptions::exact().diff_output(&diff_out)).expect("exact match");
    assert!(ok.is_match());
    assert!(!diff_out.exists(), "diff PNG must not be written when golden matches");

    // Perturb 1 pixel by +12 in R.
    let mut changed = base.clone();
    set_px(&mut changed, 8, 3, 4, [252, 180, 30, 255]);
    save_png(&other, 8, 8, &changed).unwrap();

    let file_diff = diff_png(&other, &golden, 0).expect("diff_png succeeds");
    assert_eq!(file_diff.changed_pixels, 1);
    assert_eq!(file_diff.max_channel_delta, 12);

    // Fails under exact options and writes the diff PNG.
    let err = assert_golden_png(&golden, 8, 8, &changed, &GoldenOptions::exact().diff_output(&diff_out)).unwrap_err();
    assert!(err.contains("changed"), "error should describe mismatch: {err}");
    assert!(diff_out.exists(), "diff PNG must be written on mismatch");
    let (dw, dh, diff_rgba_bytes) = voidlith::assets::decode_png(&diff_out).expect("diff PNG is valid");
    assert_eq!((dw, dh), (8, 8));
    assert!(!is_blank(dw, dh, &diff_rgba_bytes));

    // Passes under channel tolerance OR max_changed_pixels OR max_changed_ratio.
    assert!(assert_golden_png(&golden, 8, 8, &changed, &GoldenOptions::exact().channel_tolerance(12)).is_ok());
    assert!(assert_golden_png(&golden, 8, 8, &changed, &GoldenOptions::exact().max_changed_pixels(1)).is_ok());
    assert!(assert_golden_png(&golden, 8, 8, &changed, &GoldenOptions::exact().max_changed_ratio(0.02)).is_ok());
    assert!(assert_golden_png(&golden, 8, 8, &changed, &GoldenOptions::exact().max_changed_ratio(0.01)).is_err());

    // Missing golden fails unless update_golden is enabled.
    let missing = dir.join("missing/new_golden.png");
    let miss_err = assert_golden_png(&missing, 8, 8, &changed, &GoldenOptions::exact().update_golden(false)).unwrap_err();
    assert!(miss_err.contains("VOIDLITH_UPDATE_GOLDENS"), "missing golden error should name update env var: {miss_err}");
    assert!(!missing.exists());

    // Explicit update writes the golden file and returns an exact match.
    let updated = assert_golden_png(&missing, 8, 8, &changed, &GoldenOptions::exact().update_golden(true)).expect("update writes golden");
    assert!(updated.is_match());
    assert!(missing.exists());
    // Subsequent strict check against the newly written golden passes.
    assert!(assert_golden_png(&missing, 8, 8, &changed, &GoldenOptions::exact().update_golden(false)).is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn blank_detection_and_region_color_assertions() {
    assert!(is_blank(0, 0, &[]));
    assert!(assert_not_blank(0, 0, &[]).is_err());

    let black = solid_rgba(4, 4, [0, 0, 0, 255]);
    assert!(is_blank(4, 4, &black));
    assert!(assert_not_blank(4, 4, &black).unwrap_err().contains("blank"));

    let flat_sky = solid_rgba(4, 4, [30, 50, 90, 255]);
    assert!(is_blank(4, 4, &flat_sky));

    let mut scene = flat_sky.clone();
    // Paint a 2x2 red block at (1, 1)..(3, 3) with slight shade variation.
    set_px(&mut scene, 4, 1, 1, [220, 20, 10, 255]);
    set_px(&mut scene, 4, 2, 1, [240, 20, 10, 255]);
    set_px(&mut scene, 4, 1, 2, [220, 40, 10, 255]);
    set_px(&mut scene, 4, 2, 2, [240, 40, 10, 255]);

    assert!(!is_blank(4, 4, &scene));
    assert!(assert_not_blank(4, 4, &scene).is_ok());

    let rect = PixelRect::new(1, 1, 2, 2);
    let stats = region_stats(4, 4, &scene, rect).expect("valid region");
    assert_eq!(stats.pixel_count, 4);
    assert_eq!(stats.min_rgba, [220, 20, 10, 255]);
    assert_eq!(stats.max_rgba, [240, 40, 10, 255]);
    assert!((stats.mean_rgba[0] - 230.0).abs() < 1e-9);
    assert!((stats.mean_rgba[1] - 30.0).abs() < 1e-9);
    assert!((stats.mean_rgba[2] - 10.0).abs() < 1e-9);
    assert!((stats.mean_rgba[3] - 255.0).abs() < 1e-9);
    assert!(!stats.uniform);

    // Strict per-pixel bounds pass when every pixel fits and fail when a pixel exceeds.
    assert!(assert_region_color_bounds(4, 4, &scene, rect, ColorBounds::rgb([220, 20, 10], [240, 40, 10])).is_ok());
    assert!(assert_region_color_bounds(4, 4, &scene, rect, ColorBounds::rgb([225, 25, 10], [235, 35, 10])).is_err());

    // Mean bounds pass for [225..235, 25..35, 10..10] since mean is (230, 30, 10).
    assert!(assert_region_mean_color(4, 4, &scene, rect, ColorBounds::rgb([225, 25, 10], [235, 35, 10])).is_ok());
    assert!(assert_region_mean_color(4, 4, &scene, rect, ColorBounds::rgb([0, 0, 0], [100, 100, 100])).is_err());

    // Out-of-bounds or empty region returns Err.
    assert!(region_stats(4, 4, &scene, PixelRect::new(3, 3, 2, 2)).is_err());
    assert!(region_stats(4, 4, &scene, PixelRect::new(0, 0, 0, 2)).is_err());
}

#[test]
fn bgra_swizzle_and_update_env_constant() {
    assert_eq!(UPDATE_GOLDENS_ENV, "VOIDLITH_UPDATE_GOLDENS");
    let mut px = vec![10, 20, 240, 255, 5, 100, 200, 128];
    bgra_to_rgba_in_place(&mut px);
    assert_eq!(px, vec![240, 20, 10, 255, 200, 100, 5, 128]);
}
