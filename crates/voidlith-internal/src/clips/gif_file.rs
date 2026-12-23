//! A clip written as one looping GIF (SPEC.md section 18.5).
//!
//! The final image is already quantized, so the game's palette is the GIF's colour table and
//! nothing is lost. Each frame after the first holds only the box of pixels that changed,
//! with the pixels in it that did not change left transparent where the table has room for a
//! transparent entry, which keeps a clip of pixel art small.

use crate::gfx::palette::Palette;
use std::collections::HashMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

/// A GIF being written, a frame at a time, oldest first.
pub(super) struct GifFile {
    enc: gif::Encoder<BufWriter<File>>,
    /// Each palette colour's sRGB bytes, and its entry in the colour table.
    lookup: HashMap<[u8; 3], u8>,
    /// The entry for pixels that did not change, when the palette leaves one free.
    clear: Option<u8>,
    /// The last frame written, as entries of the colour table.
    last: Vec<u8>,
    w: u32,
    h: u32,
    scale: u32,
    tick_rate: u32,
    written: u32,
}

impl GifFile {
    /// Starts a GIF at `path` for frames of `w` x `h` pixels, drawn `scale` times as large,
    /// one for every second tick at `tick_rate` ticks a second. Fails without a palette.
    pub(super) fn create(path: &Path, palette: Option<&Palette>, (w, h): (u32, u32), scale: u32, tick_rate: u32) -> Result<GifFile, String> {
        let palette = palette.ok_or("the palette is off")?;
        // The engine holds no more than 256 colours in a palette, but say so if one ever does.
        if palette.colors.len() > 256 {
            return Err(format!("the palette has {} colours, more than a GIF holds", palette.colors.len()));
        }
        let (gw, gh) = (w * scale, h * scale);
        if gw > u16::MAX as u32 || gh > u16::MAX as u32 {
            return Err(format!("{gw} x {gh} pixels is larger than a GIF holds"));
        }
        let mut table = Vec::with_capacity(256 * 3);
        let mut lookup = HashMap::new();
        // The bytes the palette texture holds, which the quantizer writes (`Palette::texels`).
        for (i, c) in palette.colors.iter().enumerate() {
            let rgb = c.to_rgb8();
            lookup.entry(rgb).or_insert(i as u8);
            table.extend_from_slice(&rgb);
        }
        let clear = (palette.colors.len() < 256).then(|| {
            table.extend_from_slice(&[0, 0, 0]);
            palette.colors.len() as u8
        });
        let file = File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut enc = gif::Encoder::new(BufWriter::new(file), gw as u16, gh as u16, &table).map_err(|e| e.to_string())?;
        enc.set_repeat(gif::Repeat::Infinite).map_err(|e| e.to_string())?;
        Ok(GifFile { enc, lookup, clear, last: Vec::new(), w, h, scale, tick_rate, written: 0 })
    }

    /// Adds the next frame, as RGBA bytes. Fails on a colour that is not in the palette,
    /// which only a custom pass after the quantizer can draw.
    pub(super) fn push(&mut self, rgba: &[u8]) -> Result<(), String> {
        let mut now = Vec::with_capacity(rgba.len() / 4);
        for p in rgba.as_chunks::<4>().0 {
            let rgb = [p[0], p[1], p[2]];
            let entry = self.lookup.get(&rgb).ok_or_else(|| format!("frame {} holds #{:02x}{:02x}{:02x}, which is not in the palette (drawn by a custom pass after the quantizer?)", self.written, rgb[0], rgb[1], rgb[2]))?;
            now.push(*entry);
        }
        let (w, s) = (self.w as usize, self.scale as usize);
        // The box of pixels that changed since the last frame; all of the first frame. A frame
        // like the last is a single pixel, so that its delay still counts.
        let (x0, y0, x1, y1) = if self.last.is_empty() {
            (0, 0, self.w as usize, self.h as usize)
        } else {
            let mut b = (usize::MAX, usize::MAX, 0, 0);
            for (i, (a, z)) in now.iter().zip(&self.last).enumerate() {
                if a != z {
                    let (x, y) = (i % w, i / w);
                    b = (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1));
                }
            }
            if b.0 == usize::MAX { (0, 0, 1, 1) } else { b }
        };
        let clear = if self.last.is_empty() { None } else { self.clear };
        let (bw, bh) = (x1 - x0, y1 - y0);
        let mut buf = Vec::with_capacity(bw * bh * s * s);
        for y in y0..y1 {
            let start = buf.len();
            for x in x0..x1 {
                let i = y * w + x;
                let v = match clear {
                    Some(c) if now[i] == self.last[i] => c,
                    _ => now[i],
                };
                buf.extend(std::iter::repeat_n(v, s));
            }
            let row = start..buf.len();
            for _ in 1..s {
                buf.extend_from_within(row.clone());
            }
        }
        // Every second tick: at 60 ticks a second, 3, 3 and 4 hundredths in turn.
        let k = self.written as u64;
        let delay = ((k + 1) * 200 / self.tick_rate as u64 - k * 200 / self.tick_rate as u64) as u16;
        let frame = gif::Frame {
            width: (bw * s) as u16,
            height: (bh * s) as u16,
            left: (x0 * s) as u16,
            top: (y0 * s) as u16,
            delay,
            dispose: gif::DisposalMethod::Keep,
            transparent: clear,
            buffer: std::borrow::Cow::Owned(buf),
            ..gif::Frame::default()
        };
        self.enc.write_frame(&frame).map_err(|e| e.to_string())?;
        self.last = now;
        self.written += 1;
        Ok(())
    }

    /// Writes the end of the file.
    pub(super) fn finish(self) -> Result<(), String> {
        use std::io::Write;
        self.enc.into_inner().map_err(|e| e.to_string())?.flush().map_err(|e| e.to_string())
    }
}

/// How many pixels two RGBA frames of the same size differ in.
pub(super) fn pixels_apart(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).filter(|(p, q)| p != q).count()
}
