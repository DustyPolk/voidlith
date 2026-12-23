//! Pure-CPU palette loading (`.hex`, `.gpl`, PNG strip, `.aseprite`) and OKLab nearest-color
//! RGBA/PNG quantization.

use super::decode::{decode_png, decode_png_bytes};
use super::pack::write_png;
use crate::color::Color;
use std::path::Path;

/// Parses a `.hex` palette file (`RRGGBB` lines, optional `#`, and `ramp RRGGBB ...` lines)
/// into 1 to 256 deduplicated sRGB `[r, g, b]` entries in file order.
pub fn parse_palette_hex(text: &str) -> Result<Vec<[u8; 3]>, String> {
    let (mut hex, mut ramps) = (Vec::new(), Vec::new());
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match ramp_line(line) {
            Some(ramp) => {
                let ramp = ramp?;
                hex.extend(&ramp);
                ramps.push(ramp);
            }
            None => hex.push(hex_colour(line)?),
        }
    }
    assemble_colors(hex, ramps)
}

/// Parses a GIMP `.gpl` palette file into 1 to 256 deduplicated sRGB `[r, g, b]` entries.
pub fn parse_palette_gpl(text: &str) -> Result<Vec<[u8; 3]>, String> {
    let mut lines = text.lines().map(str::trim);
    if lines.next().map(|l| l.trim_start_matches('\u{feff}')) != Some("GIMP Palette") {
        return Err("not a GIMP palette: the first line is not `GIMP Palette`".into());
    }
    let (mut hex, mut ramps, mut alpha) = (Vec::new(), Vec::new(), false);
    for line in lines.filter(|l| !l.is_empty()) {
        if let Some(comment) = line.strip_prefix('#') {
            if let Some(ramp) = ramp_line(comment) {
                ramps.push(ramp?);
            }
        } else if let Some(channels) = line.strip_prefix("Channels:") {
            alpha = channels.trim().eq_ignore_ascii_case("rgba");
        } else if !line.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let want = if alpha { 4 } else { 3 };
            let v: Vec<u32> = line.split_whitespace().take(want).map_while(|w| w.parse::<u8>().ok()).map(u32::from).collect();
            if v.len() < want {
                return Err(format!("not a colour: {line}"));
            }
            if !alpha || v[3] > 0 {
                hex.push(v[0] << 16 | v[1] << 8 | v[2]);
            }
        }
    }
    assemble_colors(hex, ramps)
}

/// Parses a PNG palette strip (square cells of any size, alpha >= 128) into 1 to 256
/// deduplicated sRGB `[r, g, b]` entries.
pub fn parse_palette_png(bytes: &[u8]) -> Result<Vec<[u8; 3]>, String> {
    let (w, h, rgba) = decode_png_bytes(bytes)?;
    let px = |x: u32, y: u32| {
        let p = &rgba[((y * w + x) * 4) as usize..][..4];
        (p[3] >= 128).then(|| u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2]))
    };
    let mut cell = 0;
    for down in [false, true] {
        let (lines, along) = if down { (w, h) } else { (h, w) };
        let get = |i: u32, j: u32| if down { px(i, j) } else { px(j, i) };
        for i in 0..lines {
            let mut run = 1;
            for j in 1..along {
                if get(i, j) == get(i, j - 1) {
                    run += 1;
                } else {
                    cell = gcd(cell, run);
                    run = 1;
                }
            }
            cell = gcd(cell, run);
        }
    }
    let cell = cell.max(1);
    let mut rows: Vec<Vec<u32>> = (0..h / cell).map(|r| (0..w / cell).filter_map(|c| px(c * cell, r * cell)).collect()).filter(|row: &Vec<u32>| !row.is_empty()).collect();
    rows.dedup();
    assemble_colors(rows.concat(), Vec::new())
}

/// Parses an `.aseprite` or `.ase` file's embedded palette into 1 to 256 deduplicated sRGB
/// `[r, g, b]` entries.
#[cfg(feature = "aseprite")]
pub fn parse_palette_aseprite(bytes: &[u8]) -> Result<Vec<[u8; 3]>, String> {
    let (ase, extras) = super::decode::parse_aseprite(bytes.to_vec())?;
    let pal = ase.palette().ok_or("the file has no palette")?;
    let hex = (0..pal.num_colors())
        .filter_map(|i| pal.color(i))
        .filter(|c| c.alpha() > 0)
        .map(|c| u32::from(c.red()) << 16 | u32::from(c.green()) << 8 | u32::from(c.blue()))
        .collect();
    let text = extras.sprite_text.unwrap_or_default();
    let ramps = text.lines().filter_map(ramp_line).collect::<Result<_, _>>()?;
    assemble_colors(hex, ramps)
}

/// Loads palette RGB colors from `.hex`, `.gpl`, `.png` (or `.aseprite`/`.ase` with the
/// `aseprite` feature) without touching the GPU.
pub fn load_palette_colors(path: &Path) -> Result<Vec<[u8; 3]>, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let read = || std::fs::read(path).map_err(|e| e.to_string());
    let text = || read().and_then(|b| String::from_utf8(b).map_err(|_| "not UTF-8 text".to_string()));
    let res = match ext.as_str() {
        "hex" => text().and_then(|t| parse_palette_hex(&t)),
        "gpl" => text().and_then(|t| parse_palette_gpl(&t)),
        "png" => read().and_then(|b| parse_palette_png(&b)),
        #[cfg(feature = "aseprite")]
        "aseprite" | "ase" => read().and_then(|b| parse_palette_aseprite(&b)),
        #[cfg(not(feature = "aseprite"))]
        "aseprite" | "ase" => Err("Aseprite files cannot be read: built without the `aseprite` feature".into()),
        _ => Err("a palette file is .hex, .gpl, .png, .aseprite or .ase".into()),
    };
    res.map_err(|e| format!("{}: {e}", path.display()))
}

/// Quantizes straight-alpha RGBA pixels onto `palette` using perceptual OKLab nearest-color
/// matching. Transparent pixels (`a == 0`) are preserved unchanged; pixels with `a > 0` keep
/// their exact alpha and map strictly to RGB entries in `palette`.
pub fn quantize_rgba(rgba: &[u8], palette: &[[u8; 3]]) -> Result<Vec<u8>, String> {
    if palette.is_empty() {
        return Err("cannot quantize with an empty palette".into());
    }
    if !rgba.len().is_multiple_of(4) {
        return Err(format!("RGBA buffer length {} is not a multiple of 4", rgba.len()));
    }
    let pal_lab: Vec<[f32; 3]> = palette.iter().map(|&[r, g, b]| Color::rgb8(r, g, b).oklab()).collect();
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        if px[3] == 0 {
            out.extend_from_slice(px);
            continue;
        }
        let rgb = [px[0], px[1], px[2]];
        let snapped = if palette.contains(&rgb) {
            rgb
        } else {
            let want = Color::rgb8(rgb[0], rgb[1], rgb[2]).oklab();
            let mut best_i = 0usize;
            let mut best_d = f32::INFINITY;
            for (i, lab) in pal_lab.iter().enumerate() {
                let d = (lab[0] - want[0]).powi(2) + (lab[1] - want[1]).powi(2) + (lab[2] - want[2]).powi(2);
                if d < best_d {
                    best_d = d;
                    best_i = i;
                }
            }
            palette[best_i]
        };
        out.extend_from_slice(&[snapped[0], snapped[1], snapped[2], px[3]]);
    }
    Ok(out)
}

/// Decodes `src`, quantizes its RGBA pixels onto `palette`, and writes the result to `dst`.
/// Returns `(width, height)`. Refuses invalid inputs without creating or modifying `dst`.
pub fn quantize_png(src: &Path, dst: &Path, palette: &[[u8; 3]]) -> Result<(u32, u32), String> {
    if palette.is_empty() {
        return Err("cannot quantize with an empty palette".into());
    }
    let (w, h, rgba) = decode_png(src)?;
    let quantized = quantize_rgba(&rgba, palette)?;
    write_png(dst, w, h, &quantized)?;
    Ok((w, h))
}

/// Loads palette colors from `palette_path`, then quantizes `src` and writes to `dst`.
pub fn quantize_png_with_palette_file(src: &Path, dst: &Path, palette_path: &Path) -> Result<(u32, u32), String> {
    let colors = load_palette_colors(palette_path)?;
    quantize_png(src, dst, &colors)
}

fn hex_colour(word: &str) -> Result<u32, String> {
    u32::from_str_radix(word.trim_start_matches('#'), 16).ok().filter(|&v| v <= 0xffffff).ok_or_else(|| format!("not a hex colour: {word}"))
}

fn ramp_line(line: &str) -> Option<Result<Vec<u32>, String>> {
    let mut words = line.split_whitespace();
    (words.next() == Some("ramp")).then(|| words.map(hex_colour).collect())
}

fn assemble_colors(hex: Vec<u32>, ramps: Vec<Vec<u32>>) -> Result<Vec<[u8; 3]>, String> {
    let mut colours: Vec<u32> = Vec::with_capacity(hex.len());
    for v in hex.into_iter().chain(ramps.iter().flatten().copied()) {
        if !colours.contains(&v) {
            colours.push(v);
        }
    }
    if colours.is_empty() || colours.len() > 256 {
        return Err(format!("a palette needs 1 to 256 colours, found {}", colours.len()));
    }
    Ok(colours.into_iter().map(|v| [(v >> 16) as u8, (v >> 8) as u8, v as u8]).collect())
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::pack::encode_png;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("voidlith_quantize_tests").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn quantize_rgba_maps_opaque_pixels_strictly_to_palette_and_preserves_alpha() {
        let palette = [[16, 16, 24], [220, 40, 40], [40, 190, 60], [240, 230, 180]];
        let input = [
            0, 0, 0, 0, // fully transparent: must stay transparent
            123, 45, 67, 0, // fully transparent with non-zero rgb: stays untouched
            200, 30, 50, 255, // near red -> [220, 40, 40, 255]
            35, 200, 55, 128, // semi-transparent near green -> [40, 190, 60, 128]
            240, 230, 180, 255, // exact palette match -> unchanged
            5, 10, 15, 255, // near dark -> [16, 16, 24, 255]
        ];
        let out = quantize_rgba(&input, &palette).unwrap();
        assert_eq!(out.len(), input.len());
        assert_eq!(&out[0..4], &[0, 0, 0, 0]);
        assert_eq!(&out[4..8], &[123, 45, 67, 0]);
        assert_eq!(&out[8..12], &[220, 40, 40, 255]);
        assert_eq!(&out[12..16], &[40, 190, 60, 128]);
        assert_eq!(&out[16..20], &[240, 230, 180, 255]);
        assert_eq!(&out[20..24], &[16, 16, 24, 255]);

        for px in out.chunks_exact(4) {
            if px[3] > 0 {
                assert!(palette.contains(&[px[0], px[1], px[2]]), "pixel {px:?} not in palette");
            }
        }
    }

    #[test]
    fn parse_palette_formats_hex_gpl_and_png_strip() {
        let hex = "#101018\ndc2828\nramp 101018 28be3c f0e6b4\n";
        let from_hex = parse_palette_hex(hex).unwrap();
        assert_eq!(from_hex, vec![[0x10, 0x10, 0x18], [0xdc, 0x28, 0x28], [0x28, 0xbe, 0x3c], [0xf0, 0xe6, 0xb4]]);

        let gpl = "GIMP Palette\nName: Test\nColumns: 2\n# comment\n16 16 24 Dark\n220 40 40 Red\n# ramp 28be3c f0e6b4\n";
        let from_gpl = parse_palette_gpl(gpl).unwrap();
        assert_eq!(from_gpl, from_hex);

        // 2x2 cells in a 4x2 PNG strip (two colors).
        let mut strip = vec![0u8; 4 * 2 * 4];
        for y in 0..2 {
            for x in 0..2 {
                strip[((y * 4 + x) * 4) as usize..][..4].copy_from_slice(&[16, 16, 24, 255]);
                strip[((y * 4 + (x + 2)) * 4) as usize..][..4].copy_from_slice(&[220, 40, 40, 255]);
            }
        }
        let png_bytes = encode_png(4, 2, &strip).unwrap();
        let from_png = parse_palette_png(&png_bytes).unwrap();
        assert_eq!(from_png, vec![[16, 16, 24], [220, 40, 40]]);
    }

    #[test]
    fn quantize_png_round_trips_and_refuses_invalid_inputs_without_touching_dst() {
        let dir = scratch("png_roundtrip");
        let pal_path = dir.join("game.hex");
        std::fs::write(&pal_path, "101018\ndc2828\n28be3c\n").unwrap();

        let src = dir.join("src.png");
        let dst = dir.join("dst.png");
        let pixels = [210, 50, 45, 255, 0, 0, 0, 0, 45, 180, 65, 255, 12, 12, 20, 200];
        write_png(&src, 2, 2, &pixels).unwrap();

        let (w, h) = quantize_png_with_palette_file(&src, &dst, &pal_path).unwrap();
        assert_eq!((w, h), (2, 2));
        let (dw, dh, out) = decode_png(&dst).unwrap();
        assert_eq!((dw, dh), (2, 2));
        assert_eq!(&out[0..4], &[0xdc, 0x28, 0x28, 255]);
        assert_eq!(&out[4..8], &[0, 0, 0, 0]);
        assert_eq!(&out[8..12], &[0x28, 0xbe, 0x3c, 255]);
        assert_eq!(&out[12..16], &[0x10, 0x10, 0x18, 200]);

        // Empty palette or bad RGBA buffer is refused and touches nothing.
        assert!(quantize_rgba(&[0, 0, 0, 255], &[]).is_err());
        assert!(quantize_rgba(&[0, 0, 0], &[[1, 2, 3]]).is_err());
        let untouched = dir.join("never.png");
        assert!(quantize_png(&src, &untouched, &[]).is_err());
        assert!(!untouched.exists());
    }
}
