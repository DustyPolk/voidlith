//! Helpers shared by test files: `mod common;` at the top of one.

use voidlith::headless::save_png;

/// Compares an image with a reference PNG, or writes the reference when it is missing or
/// `VOIDLITH_BLESS` is set; the same rule as `tests/engine.rs`.
pub fn assert_golden(path: &str, w: u32, hgt: u32, got: &[u8]) {
    if std::env::var("VOIDLITH_BLESS").is_ok() || !std::path::Path::new(path).exists() {
        save_png(path, w, hgt, got).unwrap();
        eprintln!("wrote {path}");
        return;
    }
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut want = vec![0u8; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut want).unwrap();
    assert_eq!(want.len(), got.len(), "golden image has a different size");
    // Tolerance from SPEC.md section 19.3: at most 2/255 per channel on at most 0.1% of pixels.
    let different = want.chunks_exact(4).zip(got.chunks_exact(4)).filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 2)).count();
    assert!(different * 1000 <= (w * hgt) as usize, "{different} pixels differ from {path}");
}
