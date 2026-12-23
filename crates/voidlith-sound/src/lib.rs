//! Reading sound files with no sound device and no GPU: `wav::decode` and, with the `ogg`
//! feature, `ogg::decode`. An Ogg Vorbis file can also be decoded a part at a time, to be
//! played while it is read: `ogg::Track` holds the file and `ogg::Reader` decodes from it.

pub mod wav;

#[cfg(feature = "ogg")]
pub mod ogg;

/// The sample rate, the channel count and the samples of a WAV or an Ogg Vorbis file. Which
/// it is is read from the first four bytes, not from a file name. Without the `ogg` feature
/// an Ogg file is an error that says so.
pub fn decode(bytes: &[u8]) -> Result<(u32, usize, Vec<f32>), String> {
    match bytes.get(..4) {
        Some(b"RIFF") => wav::decode(bytes),
        #[cfg(feature = "ogg")]
        Some(b"OggS") => ogg::decode(bytes),
        #[cfg(not(feature = "ogg"))]
        Some(b"OggS") => Err("Ogg Vorbis files cannot be read: the engine was built without its `ogg` feature".into()),
        _ => Err("neither a WAV nor an Ogg Vorbis file".into()),
    }
}
