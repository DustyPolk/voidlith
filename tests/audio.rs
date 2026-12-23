//! The mixer rendered offline (SPEC.md section 16.2): no sound device is opened. Sounds
//! are made from numbers, played, and the samples that come out are compared with the
//! ones worked out by hand.

use voidlith::audio::{Audio, Bus, Command, Fade, MAX_VOICES, Mixer, VoiceId};
use voidlith::prelude::*;

const RATE: u32 = 48_000;

fn mono(samples: &[f32]) -> Sound {
    Sound::from_samples(RATE, 1, samples.to_vec()).unwrap()
}

/// Renders `frames` frames and returns the left and the right side.
fn render(mixer: &mut Mixer, frames: usize) -> (Vec<f32>, Vec<f32>) {
    let mut out = vec![9.0; frames * 2];
    mixer.render(&mut out);
    (out.iter().step_by(2).copied().collect(), out.iter().skip(1).step_by(2).copied().collect())
}

fn close(got: &[f32], want: &[f32]) {
    assert_eq!(got.len(), want.len(), "{got:?} against {want:?}");
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert!((g - w).abs() < 1e-6, "sample {i}: {got:?} against {want:?}");
    }
}

#[test]
fn one_sound_comes_out_as_it_went_in_scaled_by_its_volume_and_pan() {
    let ramp = mono(&[0.1, 0.2, 0.3, 0.4]);
    assert_eq!((ramp.rate(), ramp.channels(), ramp.frames()), (RATE, 1, 4));
    let mut mixer = Mixer::new(RATE);

    // Nothing playing: silence, and whatever was in the buffer is replaced.
    let (l, r) = render(&mut mixer, 3);
    assert_eq!((l, r), (vec![0.0; 3], vec![0.0; 3]));

    // In the middle at half volume: both sides alike, then silence, and the voice is gone.
    let voice = mixer.play(Play::new(&ramp).volume(0.5));
    assert!(mixer.is_playing(voice) && mixer.active() == 1);
    let (l, r) = render(&mut mixer, 6);
    close(&l, &[0.05, 0.1, 0.15, 0.2, 0.0, 0.0]);
    close(&r, &l);
    assert!(!mixer.is_playing(voice) && mixer.active() == 0);

    // Hard left: nothing on the right. Half right: the left side at half, the right whole.
    mixer.play(Play::new(&ramp).pan(-1.0));
    let (l, r) = render(&mut mixer, 4);
    close(&l, &[0.1, 0.2, 0.3, 0.4]);
    close(&r, &[0.0; 4]);
    mixer.play(Play::new(&ramp).pan(0.5));
    let (l, r) = render(&mut mixer, 4);
    close(&l, &[0.05, 0.1, 0.15, 0.2]);
    close(&r, &[0.1, 0.2, 0.3, 0.4]);

    // A render may stop anywhere: the sound goes on in the next one.
    mixer.play(Play::new(&ramp));
    let (first, _) = render(&mut mixer, 3);
    let (second, _) = render(&mut mixer, 3);
    close(&first, &[0.1, 0.2, 0.3]);
    close(&second, &[0.4, 0.0, 0.0]);
}

#[test]
fn sounds_playing_together_are_added_and_the_sum_is_kept_in_range() {
    let mut mixer = Mixer::new(RATE);
    let (ramp, steady) = (mono(&[0.1, 0.2, 0.3, 0.4]), mono(&[0.25; 6]));
    mixer.play(Play::new(&ramp));
    mixer.play(Play::new(&steady).pan(1.0));
    let (l, r) = render(&mut mixer, 6);
    close(&l, &[0.1, 0.2, 0.3, 0.4, 0.0, 0.0]);
    close(&r, &[0.35, 0.45, 0.55, 0.65, 0.25, 0.25]);

    // Three loud sounds at once would be 1.8: the output stops at 1, and at -1.
    let (loud, low) = (mono(&[0.6; 4]), mono(&[-0.6; 4]));
    for _ in 0..3 {
        mixer.play(Play::new(&loud).pan(-1.0));
        mixer.play(Play::new(&low).pan(1.0));
    }
    let (l, r) = render(&mut mixer, 4);
    assert_eq!((l, r), (vec![1.0; 4], vec![-1.0; 4]));
}

#[test]
fn pitch_and_sample_rate_change_how_fast_a_sound_is_read() {
    let mut mixer = Mixer::new(RATE);
    let ramp = mono(&[0.0, 0.2, 0.4, 0.6, 0.8, 1.0]);
    // An octave up: every other sample, in half the time.
    mixer.play(Play::new(&ramp).pitch(2.0));
    close(&render(&mut mixer, 4).0, &[0.0, 0.4, 0.8, 0.0]);
    // An octave down: each sample and the point half way to the next. After the last
    // sample there is no next, so it is held.
    mixer.play(Play::new(&ramp).pitch(0.5));
    close(&render(&mut mixer, 13).0, &[0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 1.0, 0.0]);
    // A sound recorded at half the mixer's rate plays at its own pitch, so it is read the same way.
    let slow = Sound::from_samples(RATE / 2, 1, vec![0.0, 0.2, 0.4]).unwrap();
    assert_eq!(slow.seconds(), 3.0 / 24_000.0);
    mixer.play(Play::new(&slow));
    close(&render(&mut mixer, 7).0, &[0.0, 0.1, 0.2, 0.3, 0.4, 0.4, 0.0]);
    // The pitch can change while the sound plays.
    let voice = mixer.play(Play::new(&ramp));
    close(&render(&mut mixer, 2).0, &[0.0, 0.2]);
    mixer.apply(Command::SetPitch { id: voice, pitch: 2.0 });
    close(&render(&mut mixer, 3).0, &[0.4, 0.8, 0.0]);
}

#[test]
fn a_looped_sound_goes_round_until_it_is_stopped_and_then_fades() {
    let mut mixer = Mixer::new(RATE);
    let saw = mono(&[0.1, 0.2, 0.3]);
    let voice = mixer.play(Play::new(&saw).looped(true));
    close(&render(&mut mixer, 8).0, &[0.1, 0.2, 0.3, 0.1, 0.2, 0.3, 0.1, 0.2]);
    // Between the last sample and the first, a looped sound blends across the seam.
    mixer.apply(Command::SetPitch { id: voice, pitch: 0.5 });
    close(&render(&mut mixer, 4).0, &[0.3, 0.2, 0.1, 0.15]);
    assert!(mixer.is_playing(voice));

    // Stopping is a fade of five milliseconds, 240 frames here, not a cut: no step between
    // two samples is larger than the sound's own plus the fade's.
    let steady = mono(&[0.5; 16]);
    let voice = mixer.play(Play::new(&steady).looped(true));
    mixer.apply(Command::StopAll);
    let mut mixer_only_steady = Mixer::new(RATE);
    let other = mixer_only_steady.play(Play::new(&steady).looped(true));
    mixer_only_steady.apply(Command::Stop { id: other });
    let (fade, _) = render(&mut mixer_only_steady, 300);
    assert!((fade[0] - 0.5 * (1.0 - 1.0 / 240.0)).abs() < 1e-5, "the first step down: {}", fade[0]);
    assert!(fade.windows(2).all(|w| w[1] <= w[0] && w[0] - w[1] < 0.5 / 239.0), "a smooth way down");
    assert!(fade[238] > 0.0 && fade[240..].iter().all(|&s| s == 0.0), "silent after 240 frames");
    assert_eq!(mixer_only_steady.active(), 0);
    render(&mut mixer, 300);
    assert!(!mixer.is_playing(voice) && mixer.active() == 0, "StopAll stopped the saw and the steady tone");
    // Stopping what has ended, or was never there, does nothing.
    mixer.apply(Command::Stop { id: voice });
    mixer.apply(Command::SetVolume { id: VoiceId(12345), volume: 3.0 });
}

/// Music: a sound with an introduction and a part that repeats.
#[test]
fn a_loop_goes_back_to_its_loop_point_and_the_seam_cannot_be_heard() {
    let mut mixer = Mixer::new(RATE);
    let steps = mono(&[0.1, 0.2, 0.3, 0.4, 0.5, 0.6]);
    // The first two frames are played once; frames 2, 3 and 4 repeat; frame 5 is never reached.
    let voice = mixer.play(Play::new(&steps).loop_between(2, 5));
    close(&render(&mut mixer, 11).0, &[0.1, 0.2, 0.3, 0.4, 0.5, 0.3, 0.4, 0.5, 0.3, 0.4, 0.5]);
    // Between frames, the last frame of the loop blends into the first of the loop, not
    // into the frame that follows it in the sound.
    mixer.apply(Command::SetPitch { id: voice, pitch: 0.5 });
    close(&render(&mut mixer, 6).0, &[0.3, 0.35, 0.4, 0.45, 0.5, 0.4]);
    mixer.apply(Command::Stop { id: voice });
    render(&mut mixer, 300);
    // `loop_from` repeats to the end of the sound. Loop points outside the sound are put right.
    mixer.play(Play::new(&steps).loop_from(4));
    close(&render(&mut mixer, 10).0, &[0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.5, 0.6, 0.5, 0.6]);
    mixer.apply(Command::StopAll);
    render(&mut mixer, 300);
    for (start, end) in [(9, 20), (4, 4), (5, 2), (0, 0)] {
        let voice = mixer.play(Play::new(&steps).loop_between(start, end));
        close(&render(&mut mixer, 8).0, &[0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.1, 0.2]);
        mixer.apply(Command::Stop { id: voice });
        render(&mut mixer, 300);
    }

    // A tune: 100 frames that swell, then a tone of four whole waves, 200 frames, to
    // repeat. Played for ten rounds, what comes out is the unbroken tone: the same as if
    // the wave had been worked out for every frame, at the seams as anywhere else.
    let wave = |n: usize| ((n % 50) as f32 * std::f32::consts::TAU / 50.0).sin() * 0.5;
    let tune: Vec<f32> = (0..100).map(|n| wave(n) * n as f32 / 100.0).chain((100..300).map(wave)).collect();
    mixer.play(Play::new(&mono(&tune)).loop_from(100));
    let (heard, _) = render(&mut mixer, 2100);
    close(&heard[..100], &tune[..100]);
    for (n, &sample) in heard.iter().enumerate().skip(100) {
        assert!((sample - wave(n)).abs() < 1e-5, "frame {n}: {sample} against {}", wave(n));
    }
    // No step across a seam is larger than the steps inside the wave.
    let largest = |part: &[f32]| part.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(largest(&heard[290..310]) <= largest(&heard[150..250]) + 1e-6);
}

#[test]
fn one_sound_fades_out_while_the_next_fades_in_and_together_they_stay_level() {
    let mut mixer = Mixer::new(RATE);
    let (first, second) = (mono(&[0.5; 64]), mono(&[0.25; 64]));
    let old = mixer.play(Play::new(&first).looped(true));
    close(&render(&mut mixer, 4).0, &[0.5; 4]);
    // A cross-fade of 480 frames, a hundredth of a second: the old sound goes down a step
    // a frame and the new one comes up by the same step.
    mixer.apply(Command::FadeOut { id: old, seconds: 0.01, curve: Fade::Linear });
    let new = mixer.play(Play::new(&second).looped(true).fade_in(0.01));
    let (heard, right) = render(&mut mixer, 500);
    for (n, &sample) in heard.iter().enumerate() {
        let across = (n as f32 / 480.0).min(1.0);
        assert!((sample - (0.5 * (1.0 - across) + 0.25 * across)).abs() < 1e-5, "frame {n}: {sample}");
    }
    close(&right, &heard);
    assert!(!mixer.is_playing(old) && mixer.is_playing(new) && mixer.active() == 1, "the old sound is gone when its fade is over");

    // The same sound on both sides of a cross-fade stays level all the way through.
    mixer.apply(Command::FadeOut { id: new, seconds: 0.02, curve: Fade::Linear });
    let again = mixer.play(Play::new(&second).looped(true).fade_in(0.02));
    close(&render(&mut mixer, 1000).0, &[0.25; 1000]);
    assert!(mixer.active() == 1);

    // A fade out begins at the level the sound has: here half way up its fade in.
    mixer.apply(Command::Stop { id: again });
    render(&mut mixer, 300);
    let voice = mixer.play(Play::new(&first).looped(true).fade_in(0.02));
    let (up, _) = render(&mut mixer, 480);
    assert!(up[0] == 0.0 && (up[479] - 0.5 * 479.0 / 960.0).abs() < 1e-5, "{} to {}", up[0], up[479]);
    mixer.apply(Command::FadeOut { id: voice, seconds: 0.01, curve: Fade::Linear });
    let (down, _) = render(&mut mixer, 500);
    assert!((down[0] - 0.25).abs() < 1e-5 && (down[240] - 0.125).abs() < 1e-5 && down[480..].iter().all(|&s| s == 0.0), "{} {}", down[0], down[240]);
    assert!(down.windows(2).all(|w| w[1] <= w[0]) && mixer.active() == 0);

    // The volume, the bus and the master still apply during a fade, and a fade of no
    // length, or of a length that is not a number, is a plain stop.
    mixer.apply(Command::BusVolume { bus: Bus::Music, volume: 0.5 });
    let voice = mixer.play(Play::new(&first).looped(true).bus(Bus::Music).volume(0.5).fade_in(0.01));
    let (up, _) = render(&mut mixer, 481);
    assert!((up[240] - 0.0625).abs() < 1e-5 && (up[480] - 0.125).abs() < 1e-5, "{} {}", up[240], up[480]);
    mixer.apply(Command::FadeOut { id: voice, seconds: f32::NAN, curve: Fade::Linear });
    render(&mut mixer, 300);
    assert_eq!(mixer.active(), 0);
}

/// The low-pass filter on a voice, which is what a wall does to a sound.
#[test]
fn a_muffled_sound_keeps_its_low_notes_and_loses_its_high_ones() {
    let tone = |hertz: f32| mono(&(0..RATE).map(|n| (n as f32 * hertz / RATE as f32 * std::f32::consts::TAU).sin() * 0.5).collect::<Vec<f32>>());
    let loud = |samples: &[f32]| (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
    // How loud a tone comes out, against how loud it went in.
    let through = |hertz: f32, cutoff: f32| {
        let mut mixer = Mixer::new(RATE);
        mixer.play(Play::new(&tone(hertz)).lowpass(cutoff));
        loud(&render(&mut mixer, 24_000).0[4800..]) / (0.5 / 2f32.sqrt())
    };
    // A filter at 500 hertz: 100 hertz comes through nearly whole, 500 at about 0.7, and
    // 8,000 at about a sixteenth.
    let (low, at, high) = (through(100.0, 500.0), through(500.0, 500.0), through(8000.0, 500.0));
    assert!(low > 0.95 && low < 1.0, "{low}");
    assert!(at > 0.6 && at < 0.8, "{at}");
    assert!(high < 0.08, "{high}");
    // The lower the cutoff, the less comes through.
    assert!(through(2000.0, 4000.0) > through(2000.0, 1000.0) && through(2000.0, 1000.0) > through(2000.0, 250.0));

    // No filter, a filter at 20,000 hertz or above, and one that is not a number: the
    // samples are the sound's own.
    let steps = mono(&[0.1, -0.2, 0.3, -0.4]);
    for cutoff in [f32::INFINITY, 20_000.0, 96_000.0, f32::NAN] {
        let mut mixer = Mixer::new(RATE);
        mixer.play(Play::new(&steps).lowpass(cutoff));
        close(&render(&mut mixer, 4).0, &[0.1, -0.2, 0.3, -0.4]);
    }

    // Muffling a sound while it plays is not a jump, and taking the muffling away again
    // gives the sound back as it was.
    let high = tone(6000.0);
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(Play::new(&high));
    let (before, _) = render(&mut mixer, 480);
    mixer.apply(Command::SetLowpass { id: voice, cutoff: 300.0 });
    let (muffled, _) = render(&mut mixer, 4800);
    let largest_step = before.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!((muffled[0] - before[479]).abs() <= largest_step, "a jump of {}", (muffled[0] - before[479]).abs());
    assert!(loud(&muffled[480..]) < 0.1 * loud(&before));
    mixer.apply(Command::SetLowpass { id: voice, cutoff: f32::INFINITY });
    let (after, _) = render(&mut mixer, 4800);
    assert!((loud(&after[480..]) / loud(&before) - 1.0).abs() < 0.01);
    // A stereo sound is filtered side by side.
    let sides = Sound::from_samples(RATE, 2, (0..2000).flat_map(|n| [if n % 2 == 0 { 0.5 } else { -0.5 }, 0.25]).collect()).unwrap();
    mixer.apply(Command::StopAll);
    render(&mut mixer, 300);
    mixer.play(Play::new(&sides).lowpass(500.0));
    let (left, right) = render(&mut mixer, 1000);
    assert!(loud(&left[100..]) < 0.05, "the left side flips at every sample and is filtered away");
    close(&right[100..], &[0.25; 900]);
}

/// The reverb: the tail a room leaves after a sound.
#[test]
fn a_reverb_leaves_a_tail_as_long_as_it_is_told_and_none_when_it_is_off() {
    // A click: one loud sample and a millisecond of silence.
    let click = mono(&std::iter::once(0.8).chain(std::iter::repeat_n(0.0, 47)).collect::<Vec<f32>>());
    let loud = |samples: &[f32]| (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
    // The frame of the last sample that can be heard.
    let last = |samples: &[f32]| samples.iter().rposition(|s| s.abs() > 1e-4).unwrap_or(0);
    // Three seconds from a click on a bus, in a reverb of this amount and length.
    let heard = |amount: f32, seconds: f32, bus: Bus| {
        let mut mixer = Mixer::new(RATE);
        mixer.apply(Command::Reverb { amount, seconds });
        mixer.play(Play::new(&click).bus(bus));
        let (left, right) = render(&mut mixer, 3 * RATE as usize);
        (left, right, mixer.reverb_running())
    };

    // Off: the click and nothing else, sample for sample, and the reverb does no work.
    let (dry, _, running) = heard(0.0, 1.0, Bus::Effects);
    assert!(dry[0] == 0.8 && dry[1..].iter().all(|&s| s == 0.0) && !running);
    // On: the click itself is untouched, and nothing comes back sooner than the shortest
    // way round, a fortieth of a second. Then the tail.
    let (wet, wet_right, _) = heard(0.5, 1.0, Bus::Effects);
    assert!(wet[0] == 0.8 && wet[1..1200].iter().all(|&s| s == 0.0));
    assert!(loud(&wet[2400..4800]) > 0.004, "{}", loud(&wet[2400..4800]));
    assert!(wet.iter().zip(&wet_right).any(|(l, r)| (l - r).abs() > 1e-3), "the two sides are not alike: the tail has width");
    // The tail dies away at the rate asked for: 60 decibels a second here, so half a
    // second on it is 30 decibels down, a thirtieth. The high end goes faster.
    let (early, late) = (loud(&wet[9600..14_400]), loud(&wet[33_600..38_400]));
    assert!(late / early > 0.004 && late / early < 0.05, "{} then {}", early, late);
    // A longer reverb is heard for longer, and twice the amount is twice as loud.
    let (short, long) = (heard(0.5, 0.5, Bus::Effects), heard(0.5, 2.0, Bus::Effects));
    assert!(last(&short.0) * 3 < last(&wet) * 2 && last(&wet) * 3 < last(&long.0) * 2, "{} {} {}", last(&short.0), last(&wet), last(&long.0));
    let full = heard(1.0, 1.0, Bus::Effects);
    assert!((loud(&full.0[2400..4800]) / loud(&wet[2400..4800]) - 2.0).abs() < 0.01);
    // When the tail has died away the reverb stops working, until the next sound.
    assert!(!short.2 && heard(0.5, 6.0, Bus::Effects).2, "half a second of reverb is over after three, six seconds of it is not");

    // The effects are in the room; music and the interface are not, unless told to be.
    for bus in [Bus::Music, Bus::Interface] {
        let (outside, _, running) = heard(0.5, 1.0, bus);
        assert!(outside == dry && !running);
    }
    let mut mixer = Mixer::new(RATE);
    mixer.apply(Command::Reverb { amount: 0.5, seconds: 1.0 });
    mixer.apply(Command::BusReverb { bus: Bus::Music, send: 0.5 });
    mixer.apply(Command::BusReverb { bus: Bus::Effects, send: 0.0 });
    mixer.play(Play::new(&click).bus(Bus::Music));
    let (half, _) = render(&mut mixer, 4800);
    assert!((loud(&half[2400..]) / loud(&wet[2400..4800]) - 0.5).abs() < 0.01);
    mixer.play(Play::new(&click));
    // Turned off in the middle of a tail, the reverb fades in five milliseconds and is then gone.
    mixer.apply(Command::Reverb { amount: 0.0, seconds: 1.0 });
    let (fading, _) = render(&mut mixer, 4800);
    assert!(fading[300..].iter().all(|&s| s == 0.0) && !mixer.reverb_running());
}

#[test]
fn a_wet_sound_and_a_dry_one_on_one_bus_and_only_the_wet_one_rings() {
    let click = |height: f32| mono(&std::iter::once(height).chain(std::iter::repeat_n(0.0, 47)).collect::<Vec<f32>>());
    let (dry_click, wet_click) = (click(0.2), click(0.5));
    let frames = 3 * RATE as usize;
    let heard = |plays: Vec<Play>| {
        let mut mixer = Mixer::new(RATE);
        mixer.apply(Command::Reverb { amount: 0.5, seconds: 1.0 });
        for play in plays {
            mixer.play(play);
        }
        render(&mut mixer, frames).0
    };
    let loud = |samples: &[f32]| (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();

    let dry = heard(vec![Play::new(&dry_click).bus(Bus::Music)]);
    assert!(dry[0] == 0.2 && dry[1..].iter().all(|&s| s == 0.0), "no send of its own on a bus that sends nothing: its own samples and silence");
    let wet = heard(vec![Play::new(&wet_click).bus(Bus::Music).reverb(1.0)]);
    assert!(wet[0] == 0.5 && loud(&wet[2400..4800]) > 0.004, "a send of 1 leaves a tail");
    let both = heard(vec![Play::new(&dry_click).bus(Bus::Music), Play::new(&wet_click).bus(Bus::Music).reverb(1.0)]);
    let sum: Vec<f32> = dry.iter().zip(&wet).map(|(d, w)| d + w).collect();
    close(&both, &sum);
    assert!(both[1..1200].iter().all(|&s| s == 0.0) && both[0] == 0.2 + 0.5 && loud(&both[2400..4800]) == loud(&wet[2400..4800]), "the dry click adds only itself");

    // The sound's send is a plain addition to the bus's: a send of 1 on the music bus is a
    // send of 0 on a bus that already sends everything.
    let on_effects = heard(vec![Play::new(&wet_click)]);
    close(&on_effects, &wet);
    let drier = heard(vec![Play::new(&dry_click).reverb(-1.0)]);
    assert!(drier[0] == 0.2 && drier[1..].iter().all(|&s| s == 0.0));
    let half = heard(vec![Play::new(&wet_click).bus(Bus::Music).reverb(0.5)]);
    close(&half[1200..], &wet[1200..].iter().map(|s| s * 0.5).collect::<Vec<f32>>());
    let half_down = heard(vec![Play::new(&wet_click).reverb(-0.5)]);
    close(&half_down[1200..], &wet[1200..].iter().map(|s| s * 0.5).collect::<Vec<f32>>());
    close(&heard(vec![Play::new(&wet_click).bus(Bus::Music).reverb(7.0)]), &wet);
    assert!(heard(vec![Play::new(&wet_click).bus(Bus::Music).reverb(f32::NAN)]).iter().skip(1).all(|&s| s == 0.0));

    let mut off = Mixer::new(RATE);
    off.play(Play::new(&wet_click).bus(Bus::Music).reverb(1.0));
    let (silent, _) = render(&mut off, 4800);
    assert!(silent[0] == 0.5 && silent[1..].iter().all(|&s| s == 0.0) && !off.reverb_running());
}

#[test]
fn a_change_of_send_moves_over_five_milliseconds_and_ends_where_a_send_from_the_start_does() {
    let tone = mono(&[0.5; 4000]);
    // The reverb is linear, so what a send that rises gives differs from a send that
    // was there from the start only by the feed the rise lacked: a little at first, and
    // nothing once the 60 decibels of a 0.3 second tail have gone by.
    let session = |from_the_start: bool| {
        let mut mixer = Mixer::new(RATE);
        mixer.apply(Command::Reverb { amount: 1.0, seconds: 0.3 });
        let voice = mixer.play(Play::new(&tone).looped(true).bus(Bus::Music).reverb(if from_the_start { 1.0 } else { 0.0 }));
        // One frame is mixed with the send as it was played, then the send changes.
        let mut out = vec![0.0; 2];
        mixer.render(&mut out);
        if !from_the_start {
            mixer.apply(Command::SetReverbSend { id: voice, send: 1.0 });
        }
        render(&mut mixer, 2 * RATE as usize).0
    };
    let (started, risen) = (session(true), session(false));
    let reverb_level = |samples: &[f32]| (samples.iter().map(|s| (s - 0.5) * (s - 0.5)).sum::<f32>() / samples.len() as f32).sqrt();
    let (early_started, early_risen) = (reverb_level(&started[1200..2400]), reverb_level(&risen[1200..2400]));
    assert!(early_risen < early_started * 0.99 && early_risen > early_started * 0.5, "{early_started} against {early_risen}");
    close(&started[RATE as usize..], &risen[RATE as usize..]);
}

#[test]
fn buses_and_the_master_scale_their_voices_and_changes_are_smoothed() {
    let mut mixer = Mixer::new(RATE);
    let steady = mono(&[0.5; 2000]);
    mixer.apply(Command::BusVolume { bus: Bus::Music, volume: 0.5 });
    mixer.apply(Command::MasterVolume { volume: 0.8 });
    let music = mixer.play(Play::new(&steady).bus(Bus::Music).pan(-1.0));
    let effect = mixer.play(Play::new(&steady).pan(1.0));
    let (l, r) = render(&mut mixer, 4);
    close(&l, &[0.5 * 0.5 * 0.8; 4]);
    close(&r, &[0.5 * 0.8; 4]);

    // The effects bus goes to zero: the right side fades out over 240 frames, the left stays.
    mixer.apply(Command::BusVolume { bus: Bus::Effects, volume: 0.0 });
    let (l, r) = render(&mut mixer, 300);
    close(&l, &[0.2; 300]);
    assert!(r[0] < 0.4 && r[0] > 0.39 && r[100] > 0.0 && r[299] == 0.0);
    assert!(r.windows(2).all(|w| w[1] <= w[0]));
    assert!(mixer.is_playing(effect), "a silent voice is still a voice");
    // One voice's own volume, raised: it rises as smoothly, and ends where it should.
    mixer.apply(Command::SetVolume { id: music, volume: 2.0 });
    let (l, _) = render(&mut mixer, 300);
    assert!(l.windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] < 0.01));
    assert!((l[299] - 0.5 * 2.0 * 0.5 * 0.8).abs() < 1e-6);
    // Moving a voice across: the left falls while the right rises.
    mixer.apply(Command::SetPan { id: music, pan: 1.0 });
    let (l, r) = render(&mut mixer, 300);
    assert!(l[299] == 0.0 && (r[299] - 0.4).abs() < 1e-6);
    // Stopping one bus leaves the other.
    mixer.apply(Command::BusVolume { bus: Bus::Effects, volume: 1.0 });
    mixer.apply(Command::StopBus { bus: Bus::Music });
    render(&mut mixer, 300);
    assert!(!mixer.is_playing(music) && mixer.is_playing(effect));
    // Values that are not numbers are ignored; values out of range are brought in.
    mixer.apply(Command::MasterVolume { volume: f32::NAN });
    mixer.apply(Command::SetPan { id: effect, pan: -7.0 });
    let (l, r) = render(&mut mixer, 300);
    assert!((l[299] - 0.4).abs() < 1e-6 && r[299] == 0.0);
}

#[test]
fn a_stereo_sound_keeps_its_sides() {
    let mut mixer = Mixer::new(RATE);
    // Left: 0.1, 0.2, 0.3. Right: -0.1, -0.2, -0.3.
    let wide = Sound::from_samples(RATE, 2, vec![0.1, -0.1, 0.2, -0.2, 0.3, -0.3]).unwrap();
    assert_eq!((wide.channels(), wide.frames()), (2, 3));
    mixer.play(Play::new(&wide));
    let (l, r) = render(&mut mixer, 4);
    close(&l, &[0.1, 0.2, 0.3, 0.0]);
    close(&r, &[-0.1, -0.2, -0.3, 0.0]);
    // Pan turns one side down; it does not move one side's sound to the other.
    mixer.play(Play::new(&wide).pan(1.0));
    let (l, r) = render(&mut mixer, 3);
    close(&l, &[0.0; 3]);
    close(&r, &[-0.1, -0.2, -0.3]);
    // What cannot be a sound is refused when it is made.
    assert!(Sound::from_samples(RATE, 3, vec![0.0; 6]).is_err());
    assert!(Sound::from_samples(RATE, 2, vec![0.0; 5]).is_err());
    assert!(Sound::from_samples(0, 1, vec![0.0; 5]).is_err());
    // An empty sound plays as nothing and takes no voice.
    mixer.play(Play::new(&mono(&[])));
    render(&mut mixer, 1);
    assert_eq!(mixer.active(), 0);
}

#[test]
fn a_sound_too_many_takes_the_place_of_the_oldest_that_does_not_loop() {
    let mut mixer = Mixer::new(RATE);
    let long = mono(&[0.001; 1000]);
    let looping = mixer.play(Play::new(&long).looped(true));
    let voices: Vec<VoiceId> = (1..MAX_VOICES).map(|_| mixer.play(Play::new(&long))).collect();
    assert_eq!(mixer.active(), MAX_VOICES);
    let extra = mixer.play(Play::new(&long));
    assert_eq!(mixer.active(), MAX_VOICES);
    assert!(mixer.is_playing(extra) && mixer.is_playing(looping), "the loop was older, and was spared");
    assert!(!mixer.is_playing(voices[0]) && mixer.is_playing(voices[1]));
    // The sounds of ended voices are handed back, not freed by the mixer.
    render(&mut mixer, 1200);
    assert_eq!(mixer.active(), 1);
    assert_eq!(mixer.take_retired().count(), MAX_VOICES);
    assert_eq!(mixer.take_retired().count(), 0);
}

#[test]
fn a_wav_file_plays_like_the_samples_it_holds() {
    // Sixteen-bit mono at the mixer's rate: a quarter, a half, minus a half.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF\x2a\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00");
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
    bytes.extend_from_slice(b"\x02\x00\x10\x00data\x06\x00\x00\x00");
    for sample in [8192i16, 16384, -16384] {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("three_samples.wav");
    std::fs::write(&path, &bytes).unwrap();
    let sound = Sound::load_wav(&path).unwrap();
    assert_eq!((sound.rate(), sound.channels(), sound.frames()), (RATE, 1, 3));
    let mut mixer = Mixer::new(RATE);
    mixer.play(Play::new(&sound));
    close(&render(&mut mixer, 4).0, &[0.25, 0.5, -0.5, 0.0]);
    // A file that is not there, and one that is not a WAV, say which file.
    assert!(Sound::load_wav("no/such/file.wav").unwrap_err().contains("no/such/file.wav"));
    std::fs::write(&path, b"not a wave").unwrap();
    assert!(Sound::load_wav(&path).unwrap_err().contains("three_samples.wav: not a WAV file"));
}

#[test]
#[ignore = "benchmark: cargo test --release --test audio -- --ignored --nocapture fade_cost"]
fn fade_cost() {
    let sound = mono(&(0..RATE).map(|n| (n as f32 * 0.05).sin() * 0.01).collect::<Vec<f32>>());
    let mut out = vec![0.0f32; 512 * 2];
    let mut cost = [0.0f64; 2];
    for (n, curve) in [Fade::Linear, Fade::EqualPower].into_iter().enumerate() {
        let mut mixer = Mixer::new(RATE);
        for _ in 0..MAX_VOICES {
            mixer.play(Play::new(&sound).looped(true).fade_in(3000.0).fade_curve(curve));
        }
        for _ in 0..200 {
            mixer.render(&mut out);
        }
        let mut batches: Vec<f64> = (0..5)
            .map(|_| {
                let start = std::time::Instant::now();
                for _ in 0..2000 {
                    mixer.render(std::hint::black_box(&mut out));
                }
                start.elapsed().as_secs_f64() * 1e6 / 2000.0
            })
            .collect();
        batches.sort_by(|a, b| a.partial_cmp(b).unwrap());
        cost[n] = batches[2];
        println!("{curve:?}: {:.1} us a block, {:.2} us a voice", cost[n], cost[n] / MAX_VOICES as f64);
    }
    assert!(cost[1] / (MAX_VOICES as f64) < 2.6, "an equal-power fade costs {:.2} us a voice a block", cost[1] / MAX_VOICES as f64);
}

/// What a game does goes through `Audio` and a queue to the mixer. Here
/// the far end is rendered by the test, where a running game has the sound device's thread.
mod through_the_queue {
    use super::*;

    #[test]
    fn commands_sent_through_the_queue_give_the_samples_a_mixer_used_directly_gives() {
        let (ramp, steady) = (mono(&[0.1, 0.2, 0.3, 0.4]), mono(&[0.25; 2000]));
        // The same session twice: once on a mixer in hand, once through `Audio`.
        let mut direct = Mixer::new(RATE);
        let (mut audio, mut output) = Audio::offline(RATE);
        assert!(audio.connected() && audio.rate() == Some(RATE));

        let d_ramp = direct.play(Play::new(&ramp).volume(0.5).pan(-0.5));
        let d_loop = direct.play(Play::new(&steady).looped(true).bus(Bus::Music).pitch(1.5));
        let a_ramp = audio.play(Play::new(&ramp).volume(0.5).pan(-0.5));
        let a_loop = audio.play(Play::new(&steady).looped(true).bus(Bus::Music).pitch(1.5));
        assert_ne!(a_ramp, a_loop, "each sound gets a handle at once, before anything is rendered");
        let compare = |direct: &mut Mixer, output: &mut voidlith::audio::AudioOutput, frames: usize| {
            let (mut a, mut b) = (vec![0.0; frames * 2], vec![0.0; frames * 2]);
            direct.render(&mut a);
            output.render(&mut b);
            assert_eq!(a, b);
            a
        };
        let first = compare(&mut direct, &mut output, 6);
        close(&first[..4], &[0.05 + 0.25, 0.025 + 0.25, 0.1 + 0.25, 0.05 + 0.25]);

        // Everything else a game can ask, in step on both.
        direct.apply(Command::SetVolume { id: d_loop, volume: 0.5 });
        direct.apply(Command::SetPan { id: d_loop, pan: 1.0 });
        direct.apply(Command::SetPitch { id: d_loop, pitch: 0.75 });
        direct.apply(Command::BusVolume { bus: Bus::Music, volume: 0.6 });
        direct.apply(Command::MasterVolume { volume: 0.9 });
        audio.set_volume(a_loop, 0.5);
        audio.set_pan(a_loop, 1.0);
        audio.set_pitch(a_loop, 0.75);
        audio.set_bus_volume(Bus::Music, 0.6);
        audio.set_master_volume(0.9);
        compare(&mut direct, &mut output, 400);
        direct.play(Play::new(&ramp));
        audio.play(&ramp);
        direct.apply(Command::Stop { id: d_ramp });
        audio.stop(a_ramp);
        direct.apply(Command::StopBus { bus: Bus::Music });
        audio.stop_bus(Bus::Music);
        let last = compare(&mut direct, &mut output, 400);
        assert!(last[..8].iter().any(|&s| s != 0.0) && last[600..].iter().all(|&s| s == 0.0));
        assert_eq!((output.mixer().active(), audio.dropped_commands()), (0, 0));
        audio.stop_all();
        audio.stop(a_loop);
        compare(&mut direct, &mut output, 4);
    }

    #[test]
    fn with_nothing_listening_playing_costs_nothing() {
        let short = mono(&[0.5; 8]);
        let mut silent = Audio::silent();
        assert!(!silent.connected() && silent.rate().is_none());
        let first = silent.play(&short);
        for _ in 0..5000 {
            silent.play(&short);
        }
        // Handles are still handed out, and every call on one is harmless.
        silent.stop(first);
        silent.set_volume(first, 0.5);
        silent.update();
        assert_eq!(silent.dropped_commands(), 0);

        // Ended sounds go back to the game side, which lets go of them in `update`.
        let (mut audio, mut output) = Audio::offline(RATE);
        audio.play(&short);
        audio.play(&short);
        let mut out = vec![0.0; 64];
        output.render(&mut out);
        assert_eq!(output.mixer().active(), 0, "both sounds have ended");
        audio.update();
    }

    #[test]
    fn a_full_queue_drops_commands_and_counts_them() {
        let (mut audio, mut output) = Audio::offline(RATE);
        let short = mono(&[0.5; 8]);
        // Nobody renders: the queue holds 1024 commands and the rest are counted.
        for _ in 0..1500 {
            audio.play(&short);
        }
        assert_eq!(audio.dropped_commands(), 1500 - 1024);
        // Once the other end takes them, there is room again.
        let mut out = vec![0.0; 64];
        output.render(&mut out);
        audio.play(&short);
        assert_eq!(audio.dropped_commands(), 1500 - 1024);
        // The mixer met 1024 sounds with 64 voices: it kept the newest and stayed in range.
        assert_eq!(out[0], 1.0);
        output.render(&mut out);
        audio.update();
    }

    #[test]
    fn a_new_piece_of_music_fades_in_as_the_old_one_fades_out() {
        let (mut audio, mut output) = Audio::offline(RATE);
        // The left side of the next `frames` frames.
        let render = |output: &mut voidlith::audio::AudioOutput, frames: usize| {
            let mut out = vec![9.0; frames * 2];
            output.render(&mut out);
            (out.iter().step_by(2).copied().collect::<Vec<f32>>(), ())
        };
        let (first, second) = (mono(&[0.4; 32]), mono(&[0.2, 0.2, 0.1, 0.1]));
        // Music loops and is on the music bus without being told to.
        assert!(audio.music().is_none());
        let old = audio.play_music(&first, 0.0);
        assert_eq!(audio.music(), Some(old));
        close(&render(&mut output, 100).0, &[0.4; 100]);
        // The second piece has a loop point: its first two frames are played once.
        let new = audio.play_music(Play::new(&second).loop_from(2), 0.01);
        assert!(audio.music() == Some(new) && new != old);
        let (heard, _) = render(&mut output, 600);
        for (n, &sample) in heard.iter().enumerate() {
            let across = (n as f32 / 480.0).min(1.0);
            let second = if n < 2 { 0.2 } else { 0.1 };
            assert!((sample - (0.4 * (1.0 - across) + second * across)).abs() < 1e-5, "frame {n}: {sample}");
        }
        assert_eq!(output.mixer().active(), 1);
        // The music bus turns it down, and effects do not replace it.
        audio.set_bus_volume(Bus::Music, 0.5);
        audio.play(&first);
        render(&mut output, 300);
        assert_eq!(audio.music(), Some(new));
        close(&render(&mut output, 4).0, &[0.05; 4]);
        // Stopping the music is a fade too, and afterwards there is none.
        audio.stop_music(0.01);
        assert!(audio.music().is_none());
        let (heard, _) = render(&mut output, 500);
        assert!((heard[240] - 0.025).abs() < 1e-5 && heard[480..].iter().all(|&s| s == 0.0), "{}", heard[240]);
        assert_eq!(output.mixer().active(), 0);
        audio.stop_music(1.0);
    }

    fn tone(hertz: f32) -> Sound {
        mono(&(0..RATE).map(|n| (n as f32 * hertz / RATE as f32 * std::f32::consts::TAU).sin() * 0.5).collect::<Vec<f32>>())
    }

    fn left_of(output: &mut voidlith::audio::AudioOutput, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        output.render(&mut out);
        out.iter().step_by(2).copied().collect()
    }

    fn music_change(equal_power: bool, seconds: f32) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
        let (low, high) = (tone(440.0), tone(660.0));
        let total = RATE as usize * 3;
        let mut together = Audio::offline(RATE);
        let mut old_alone = Audio::offline(RATE);
        let mut new_alone = Audio::offline(RATE);
        let change = |audio: &mut Audio, play: Play| if equal_power { audio.cross_fade(play, seconds) } else { audio.play_music(play, seconds) };
        for audio in [&mut together.0, &mut old_alone.0] {
            audio.play_music(Play::new(&low), 0.0);
        }
        let mut mixed = left_of(&mut together.1, RATE as usize);
        let mut old = left_of(&mut old_alone.1, RATE as usize);
        let mut new = vec![0.0; RATE as usize];
        change(&mut together.0, Play::new(&high).looped(true));
        change(&mut old_alone.0, Play::new(&high).volume(0.0).looped(true));
        change(&mut new_alone.0, Play::new(&high).looped(true));
        mixed.extend(left_of(&mut together.1, total - RATE as usize));
        old.extend(left_of(&mut old_alone.1, total - RATE as usize));
        new.extend(left_of(&mut new_alone.1, total - RATE as usize));
        (mixed, old, new)
    }

    fn worst_window(old: &[f32], new: &[f32], size: usize, level: f32, from: usize, to: usize) -> f32 {
        let power = |part: &[f32]| part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32;
        (from..to - size)
            .step_by(size)
            .map(|at| 10.0 * ((power(&old[at..at + size]) + power(&new[at..at + size])) / level).log10())
            .fold(0.0f32, |worst, db| if db.abs() > worst.abs() { db } else { worst })
    }

    #[test]
    fn an_equal_power_cross_fade_keeps_the_power_of_two_tunes_flat() {
        let level = 0.5 * 0.5 / 2.0;
        let (from, to) = (RATE as usize, RATE as usize * 3);
        let (mixed, old, new) = music_change(true, 2.0);
        for (n, ((m, o), w)) in mixed.iter().zip(&old).zip(&new).enumerate() {
            assert!((m - (o + w)).abs() < 1e-5, "frame {n}: {m} against {o} + {w}");
        }
        let equal = worst_window(&old, &new, 480, level, from, to);
        let (_, old, new) = music_change(false, 2.0);
        let linear = worst_window(&old, &new, 480, level, from, to);
        println!("equal power, worst window {equal:.2} dB from level; linear, worst window {linear:.1} dB");
        assert!(equal.abs() < 0.25, "equal power is {equal} dB from level");
        assert!((-3.2..-2.5).contains(&linear), "linear is {linear} dB from level");

        let (mut audio, mut output) = Audio::offline(RATE);
        let (left, right) = (mono(&[0.5; 64]), mono(&[0.5; 64]));
        audio.play_music(Play::new(&left).pan(-1.0), 0.0);
        render_stereo(&mut output, 100);
        audio.cross_fade(Play::new(&right).pan(1.0), 2.0);
        let (l, r) = render_stereo(&mut output, RATE as usize * 3);
        for (n, (l, r)) in l.iter().zip(&r).enumerate() {
            assert!((l * l + r * r - 0.25).abs() < 1e-5, "frame {n}: {l} and {r}");
        }
        assert_eq!(output.mixer().active(), 1);
    }

    fn render_stereo(output: &mut voidlith::audio::AudioOutput, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let mut out = vec![0.0; frames * 2];
        output.render(&mut out);
        (out.iter().step_by(2).copied().collect(), out.iter().skip(1).step_by(2).copied().collect())
    }

    #[test]
    fn a_send_through_the_queue_gives_what_one_on_a_mixer_in_hand_gives() {
        let click = mono(&std::iter::once(0.5).chain(std::iter::repeat_n(0.0, 47)).collect::<Vec<f32>>());
        let mut direct = Mixer::new(RATE);
        let (mut audio, mut output) = Audio::offline(RATE);
        direct.apply(Command::Reverb { amount: 0.5, seconds: 1.0 });
        audio.set_reverb(0.5, 1.0);
        let d = direct.play(Play::new(&click).bus(Bus::Music));
        direct.apply(Command::SetReverbSend { id: d, send: 0.5 });
        let a = audio.play(Play::new(&click).bus(Bus::Music));
        audio.set_reverb_send(a, 0.5);
        let (mut want, mut got) = (vec![0.0; 9600], vec![0.0; 9600]);
        direct.render(&mut want);
        output.render(&mut got);
        assert_eq!(want, got);
        assert!(want[2400..].iter().any(|&s| s != 0.0), "the click leaves a tail");
    }

    #[test]
    fn sounds_have_names_for_scripts_to_use() {
        let mut audio = Audio::silent();
        assert!(audio.sound("blip").is_none());
        audio.add("blip", mono(&[0.1, 0.2]));
        audio.add("blip", mono(&[0.1, 0.2, 0.3]));
        assert_eq!(audio.sound("blip").map(|s| s.frames()), Some(3), "a name taken again gets the new sound");
        assert!(audio.load_wav("missing", "no/such/file.wav").is_err() && audio.sound("missing").is_none());
    }
}

#[cfg(feature = "lua")]
#[test]
fn cross_fade_from_lua() {
    use voidlith::headless::HeadlessGame;
    #[derive(Clone)]
    struct Empty;
    impl Game for Empty {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let tone = |hertz: f32| mono(&(0..4800).map(|n| (n as f32 * hertz / RATE as f32 * std::f32::consts::TAU).sin() * 0.5).collect::<Vec<f32>>());
    let (a, b) = (tone(440.0), tone(660.0));
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, |_| Empty).unwrap();
    h.engine.hot_reload.enabled = false;
    let mut scripted = h.engine.audio.connect_offline(RATE);
    h.engine.audio.add("a", a.clone());
    h.engine.audio.add("b", b.clone());
    let src = "return { update = function(self)
        local tick = time.tick()
        if tick == 0 then
            audio.music('a')
        elseif tick == 1 then
            audio.cross_fade('b', 1)
        end
    end }";
    h.engine.scripts.load_source("band", src).unwrap();
    h.engine.ctx().spawn_scripted("band", Actor::at(Vec2::ZERO)).unwrap();
    let ticks = 70;
    let mut heard = Vec::new();
    for _ in 0..ticks {
        h.step();
        let mut out = vec![0.0f32; 800 * 2];
        scripted.render(&mut out);
        heard.extend(out);
    }
    assert!(h.engine.scripts.take_errors().is_empty());

    let (mut audio, mut output) = Audio::offline(RATE);
    let mut want = Vec::new();
    for tick in 0..ticks {
        match tick {
            0 => drop(audio.play_music(&a, 0.0)),
            1 => drop(audio.cross_fade(&b, 1.0)),
            _ => {}
        }
        let mut out = vec![0.0f32; 800 * 2];
        output.render(&mut out);
        want.extend(out);
    }
    assert!(heard.iter().any(|&s| s != 0.0));
    close(&heard, &want);
    assert!(h.engine.audio.music().is_some());

    h.engine.scripts.load_source("typo", "return { spawn = function(self) audio.cross_fade('won', 1) end }").unwrap();
    h.engine.ctx().spawn_scripted("typo", Actor::at(Vec2::ZERO)).unwrap();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.len() == 1 && errors[0].contains("there is no sound named 'won'"), "{errors:?}");

    let music = h.engine.audio.music();
    h.engine.scripts.load_source("no_seconds", "return { spawn = function(self) audio.cross_fade('a') end }").unwrap();
    h.engine.ctx().spawn_scripted("no_seconds", Actor::at(Vec2::ZERO)).unwrap();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.len() == 1 && errors[0].contains("audio.cross_fade(name, seconds) needs 'seconds'"), "{errors:?}");
    assert_eq!(h.engine.audio.music(), music, "a call that fails leaves the music as it was");
}

/// Ogg Vorbis. The files in `tests/assets` were made from the WAV files
/// beside them with `ffmpeg -c:a libvorbis -q:a 8`. Vorbis does not keep samples exactly,
/// so the two are compared by how far apart they are.
#[cfg(feature = "ogg")]
mod ogg_vorbis {
    use super::*;

    /// Both sides of a sound, as it comes out of a mixer running at the sound's own rate.
    fn played(sound: &Sound) -> (Vec<f32>, Vec<f32>) {
        let mut mixer = Mixer::new(sound.rate());
        mixer.play(Play::new(sound));
        render(&mut mixer, sound.frames())
    }

    /// How far `got` is from `want`, as a share of how loud `want` is: 0 is the same sound,
    /// 1 is as far off as silence.
    fn distance(got: &[f32], want: &[f32]) -> f32 {
        assert_eq!(got.len(), want.len());
        let off: f32 = got.iter().zip(want).map(|(g, w)| (g - w) * (g - w)).sum();
        let loud: f32 = want.iter().map(|w| w * w).sum();
        (off / loud).sqrt()
    }

    /// The most a decoded side may differ from the WAV. The files measure 0.008 to 0.017;
    /// a sound that came out one frame late measures 0.05 or more.
    const CODEC_ERROR: f32 = 0.03;

    #[test]
    fn an_ogg_vorbis_file_decodes_to_the_wav_it_was_made_from() {
        for (name, rate, channels) in [("chord", 22_050, 1), ("sides", 44_100, 2)] {
            let wav = Sound::load_wav(format!("tests/assets/{name}.wav")).unwrap();
            let ogg = Sound::load_ogg(format!("tests/assets/{name}.ogg")).unwrap();
            // The same length to the frame: nothing added at the start or left on at the end.
            assert_eq!((wav.rate(), wav.channels(), wav.frames()), (rate, channels, 8820), "{name}.wav");
            assert_eq!((ogg.rate(), ogg.channels(), ogg.frames()), (rate, channels, 8820), "{name}.ogg");
            let ((wav_l, wav_r), (ogg_l, ogg_r)) = (played(&wav), played(&ogg));
            let (left, right) = (distance(&ogg_l, &wav_l), distance(&ogg_r, &wav_r));
            assert!(left < CODEC_ERROR && right < CODEC_ERROR, "{name}: left {left}, right {right}");
            // The measure is sharp enough to matter: a frame late is outside it, and so are
            // the two sides of the stereo file the wrong way round.
            assert!(distance(&ogg_l[1..], &wav_l[..8819]) > CODEC_ERROR, "{name}");
            assert!(channels == 1 || distance(&ogg_l, &wav_r) > 1.0, "{name}");
        }
    }

    #[test]
    fn a_file_is_read_by_what_it_holds_and_a_bad_one_says_what_is_wrong() {
        // `load` looks at the first bytes, not at the name.
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
        let (as_wav, as_ogg) = (dir.join("an_ogg_named.wav"), dir.join("a_wav_named.ogg"));
        std::fs::copy("tests/assets/chord.ogg", &as_wav).unwrap();
        std::fs::copy("tests/assets/chord.wav", &as_ogg).unwrap();
        for path in [&as_wav, &as_ogg] {
            let sound = Sound::load(path).unwrap();
            assert_eq!((sound.rate(), sound.channels(), sound.frames()), (22_050, 1, 8820));
        }
        let mut audio = Audio::silent();
        assert_eq!(audio.load("chord", "tests/assets/chord.ogg").unwrap().frames(), 8820);
        assert_eq!(audio.sound("chord").map(|s| s.frames()), Some(8820));

        let ogg = std::fs::read("tests/assets/chord.ogg").unwrap();
        // The same chord encoded again as a stream with another serial number.
        let again = std::fs::read("tests/assets/chord_again.ogg").unwrap();
        for (bytes, problem) in [
            (&b"not a sound"[..], "neither a WAV nor an Ogg Vorbis file"),
            (&b"OggS and then nothing of use"[..], "not Ogg Vorbis"),
            (&ogg[..ogg.len() / 2], "damaged"),
            (&ogg[..ogg.len() - 100], "damaged"),
            (&[&ogg[..ogg.len() - 100], &[0u8; 100][..]].concat()[..], "damaged"),
            (&[&ogg[..], &again[..]].concat()[..], "more than one stream"),
        ] {
            let error = Sound::from_bytes(bytes).unwrap_err();
            assert!(error.contains(problem), "{error}");
        }
        assert!(Sound::from_ogg(b"RIFF").unwrap_err().contains("not an Ogg file"));
        let error = Sound::load("no/such/file.ogg").unwrap_err();
        assert!(error.contains("no/such/file.ogg"), "{error}");
    }
}

/// Without the `ogg` feature the decoder is not compiled, and asking for it says so.
#[cfg(not(feature = "ogg"))]
#[test]
fn without_the_ogg_feature_an_ogg_file_is_refused_and_a_wav_still_loads() {
    let error = Sound::load("tests/assets/chord.ogg").unwrap_err();
    assert!(error.contains("chord.ogg") && error.contains("built without its `ogg` feature"), "{error}");
    assert_eq!(Sound::load("tests/assets/chord.wav").unwrap().frames(), 8820);
}

/// The cost of a block with 64 voices on the effects bus, with and without sends of their own.
/// Run with `cargo test --release --test audio -- --ignored --nocapture send_cost`.
#[test]
#[ignore]
fn send_cost() {
    // Nanoseconds this thread has run on a processor: a machine with other work on it takes
    // nothing from it, as it takes from a clock on the wall.
    let on_cpu = || std::fs::read_to_string("/proc/thread-self/schedstat").unwrap().split_whitespace().next().unwrap().parse::<u64>().unwrap();
    let tone = mono(&(0..48_000).map(|i| (i as f32 * 0.05).sin() * 0.01).collect::<Vec<f32>>());
    let median_microseconds = |amount: f32, own: bool| {
        let mut mixer = Mixer::new(RATE);
        mixer.apply(Command::Reverb { amount, seconds: 1.8 });
        for n in 0..MAX_VOICES {
            let play = Play::new(&tone).looped(true).pan(n as f32 / 32.0 - 1.0);
            mixer.play(if own { play.reverb(n as f32 / 64.0 - 0.25) } else { play });
        }
        let mut out = vec![0.0; 512 * 2];
        for _ in 0..200 {
            mixer.render(&mut out);
        }
        let mut batches: Vec<f64> = (0..5)
            .map(|_| {
                let start = on_cpu();
                for _ in 0..2000 {
                    mixer.render(&mut out);
                }
                (on_cpu() - start) as f64 / 1e3 / 2000.0
            })
            .collect();
        batches.sort_by(f64::total_cmp);
        batches[2]
    };
    println!("send_cost reverb 0.35, no sends: {:.2} us", median_microseconds(0.35, false));
    println!("send_cost reverb 0, no sends: {:.2} us", median_microseconds(0.0, false));
    println!("send_cost reverb 0.35, sends of their own: {:.2} us", median_microseconds(0.35, true));
    println!("send_cost reverb 0, sends of their own: {:.2} us", median_microseconds(0.0, true));
}
