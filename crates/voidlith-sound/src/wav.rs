//! Reading WAV files: uncompressed PCM, the only kind the engine takes.

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The sample rate, the channel count (1 or 2) and the samples of a WAV file.
pub fn decode(bytes: &[u8]) -> Result<(u32, usize, Vec<f32>), String> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    // (format tag, channels, rate, bits per sample)
    let mut format: Option<(u16, usize, u32, u16)> = None;
    let mut at = 12;
    // Chunks: a four-letter name, a length, that many bytes, and a pad byte after an odd length.
    while at + 8 <= bytes.len() {
        let (name, len) = (&bytes[at..at + 4], u32_at(bytes, at + 4) as usize);
        let body = at + 8;
        // A length that runs past the end is cut short: recorders that were stopped early leave one.
        let end = body.saturating_add(len).min(bytes.len());
        if name == b"fmt " {
            if end - body < 16 {
                return Err("its format chunk is too short".into());
            }
            let mut tag = u16_at(bytes, body);
            // The extensible format keeps the real tag in the first two bytes of a longer field.
            if tag == 0xfffe && end - body >= 26 {
                tag = u16_at(bytes, body + 24);
            }
            format = Some((tag, u16_at(bytes, body + 2) as usize, u32_at(bytes, body + 4), u16_at(bytes, body + 14)));
        } else if name == b"data" {
            let (tag, channels, rate, bits) = format.ok_or("its samples come before its format")?;
            if channels == 0 || rate == 0 {
                return Err("it has no channels or no sample rate".into());
            }
            let one: fn(&[u8]) -> f32 = match (tag, bits) {
                (1, 8) => |b| (b[0] as f32 - 128.0) / 128.0,
                (1, 16) => |b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
                (1, 24) => |b| (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
                (1, 32) => |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
                (3, 32) => |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                _ => return Err(format!("it is not plain PCM (format {tag}, {bits} bits); save it as 16-bit PCM")),
            };
            let width = bits as usize / 8;
            let kept = channels.min(2);
            let frames = (end - body) / (width * channels);
            let mut samples = Vec::with_capacity(frames * kept);
            for frame in bytes[body..body + frames * width * channels].chunks_exact(width * channels) {
                for channel in 0..kept {
                    samples.push(one(&frame[channel * width..]));
                }
            }
            return Ok((rate, kept, samples));
        }
        at = end + (len & 1);
    }
    Err("it has no samples".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAV file around `data`, with the given format.
    fn wav(tag: u16, channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        let block = channels * bits / 8;
        out.extend_from_slice(&(rate * block as u32).to_le_bytes());
        out.extend_from_slice(&block.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        // A chunk the reader does not know, of odd length, to be skipped with its pad byte.
        out.extend_from_slice(b"LIST\x03\x00\x00\x00abc\x00");
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn each_sample_format_decodes_to_the_same_numbers() {
        // Half, minus half, and silence, in every width the reader takes.
        let sixteen: Vec<u8> = [16384i16, -16384, 0].iter().flat_map(|s| s.to_le_bytes()).collect();
        assert_eq!(decode(&wav(1, 1, 22050, 16, &sixteen)), Ok((22050, 1, vec![0.5, -0.5, 0.0])));
        assert_eq!(decode(&wav(1, 1, 8000, 8, &[192, 64, 128])), Ok((8000, 1, vec![0.5, -0.5, 0.0])));
        let twenty_four = [0x00, 0x00, 0x40, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00];
        assert_eq!(decode(&wav(1, 1, 48000, 24, &twenty_four)), Ok((48000, 1, vec![0.5, -0.5, 0.0])));
        let thirty_two: Vec<u8> = [1i32 << 30, -(1 << 30), 0].iter().flat_map(|s| s.to_le_bytes()).collect();
        assert_eq!(decode(&wav(1, 1, 44100, 32, &thirty_two)), Ok((44100, 1, vec![0.5, -0.5, 0.0])));
        let float: Vec<u8> = [0.5f32, -0.5, 0.0].iter().flat_map(|s| s.to_le_bytes()).collect();
        assert_eq!(decode(&wav(3, 1, 44100, 32, &float)), Ok((44100, 1, vec![0.5, -0.5, 0.0])));
    }

    #[test]
    fn stereo_stays_stereo_and_more_channels_lose_all_but_two() {
        let frames: Vec<u8> = [8192i16, -8192, 16384, -16384].iter().flat_map(|s| s.to_le_bytes()).collect();
        assert_eq!(decode(&wav(1, 2, 44100, 16, &frames)), Ok((44100, 2, vec![0.25, -0.25, 0.5, -0.5])));
        // The same bytes as one frame of four channels: the first two are kept.
        assert_eq!(decode(&wav(1, 4, 44100, 16, &frames)), Ok((44100, 2, vec![0.25, -0.25])));
    }

    #[test]
    fn what_is_not_plain_pcm_is_refused_with_a_reason() {
        assert!(decode(b"OggS and so on, not a wave file at all").unwrap_err().contains("not a WAV"));
        // Format 85 is MP3 in a WAV wrapper.
        assert!(decode(&wav(85, 2, 44100, 16, &[0; 8])).unwrap_err().contains("save it as 16-bit PCM"));
        assert!(decode(&wav(1, 1, 44100, 16, &[])).is_ok_and(|(_, _, s)| s.is_empty()));
        let mut cut = wav(1, 1, 44100, 16, &[0, 64, 0, 64]);
        cut.truncate(cut.len() - 1);
        assert_eq!(decode(&cut).map(|(_, _, s)| s), Ok(vec![0.5]), "a file cut short keeps its whole frames");
        assert!(decode(&cut[..48]).unwrap_err().contains("no samples"), "the file ends before its data chunk");
        assert!(decode(&cut[..20]).unwrap_err().contains("format chunk is too short"));
    }
}
