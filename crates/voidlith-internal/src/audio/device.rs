//! Optional OS sound-device edge adapter (`cpal`, gated on `feature = "audio"`).
//!
//! Pure-CPU `Audio`, command transport, offline mixing (`AudioOutput`), and Ogg streaming
//! live outside this module so headless and no-`cpal` builds exercise the full audio stack
//! without system audio libraries.

#[cfg(feature = "audio")]
use super::output::AudioOutput;

/// Owns the open `cpal::Stream` when `feature = "audio"` is enabled, or collapses to a
/// zero-sized stand-in without hardware audio.
#[derive(Default)]
pub(super) struct Device {
    #[cfg(feature = "audio")]
    stream: Option<cpal::Stream>,
}

impl Device {
    /// Drops any open hardware stream.
    pub(super) fn close(&mut self) {
        #[cfg(feature = "audio")]
        {
            self.stream = None;
        }
    }

    #[cfg(feature = "audio")]
    pub(super) fn open<L>(&mut self, build: impl FnOnce(u32) -> (L, AudioOutput)) -> Result<L, String> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let device = cpal::default_host().default_output_device().ok_or("there is no sound output device")?;
        let supported = device.default_output_config().map_err(|e| format!("the sound device gave no output format: {e}"))?;
        let config = supported.config();
        let (link, output) = build(config.sample_rate);
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => start::<f32>(&device, config, output),
            cpal::SampleFormat::I16 => start::<i16>(&device, config, output),
            cpal::SampleFormat::U16 => start::<u16>(&device, config, output),
            cpal::SampleFormat::I32 => start::<i32>(&device, config, output),
            other => return Err(format!("the sound device wants samples as {other:?}, which is not supported")),
        }
        .map_err(|e| format!("the sound device could not be opened: {e}"))?;
        stream.play().map_err(|e| format!("the sound device could not be started: {e}"))?;
        self.stream = Some(stream);
        Ok(link)
    }

    #[cfg(feature = "audio")]
    pub(super) fn resume(&self) {
        use cpal::traits::StreamTrait;
        if let Some(stream) = &self.stream
            && let Err(e) = stream.play()
        {
            eprintln!("voidlith: the sound device could not be started: {e}");
        }
    }
}

/// Builds the device stream whose callback renders `output`. The callback runs on the
/// device's thread and takes no memory: its scratch buffer is made here.
#[cfg(feature = "audio")]
fn start<T>(device: &cpal::Device, config: cpal::StreamConfig, mut output: AudioOutput) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    use cpal::traits::DeviceTrait;
    /// Frames mixed in one go. A device that asks for more gets them in several goes.
    const CHUNK: usize = 2048;
    let channels = (config.channels as usize).max(1);
    let mut stereo = vec![0.0f32; CHUNK * 2];
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            for chunk in data.chunks_mut(CHUNK * channels) {
                let frames = chunk.len() / channels;
                let mixed = &mut stereo[..frames * 2];
                output.render(mixed);
                for (frame, lr) in chunk.chunks_mut(channels).zip(mixed.as_chunks::<2>().0) {
                    if channels == 1 {
                        // One speaker: both sides, halved so that the sum stays in range.
                        frame[0] = T::from_sample((lr[0] + lr[1]) * 0.5);
                    } else {
                        // The front pair gets the mix; any further channels stay silent.
                        frame[0] = T::from_sample(lr[0]);
                        frame[1] = T::from_sample(lr[1]);
                        for rest in &mut frame[2..] {
                            *rest = T::from_sample(0.0);
                        }
                    }
                }
            }
        },
        |e| eprintln!("voidlith: the sound device reported an error: {e}"),
        None,
    )
}
