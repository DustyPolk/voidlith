//! Chip voices and envelopes rendered offline (SPEC.md section 16.2). Each test works out
//! its reference in whole numbers from the definitions there, not from `src/audio/chip.rs`.

use voidlith::audio::{Bus, Command, Envelope, Fade, MAX_VOICES, Mixer, Play, Sound, Tone, VoiceId, Wave};

const RATE: u32 = 48_000;

/// Renders `frames` frames and returns the left side, which the right side must equal.
fn render(mixer: &mut Mixer, frames: usize) -> Vec<f32> {
    let mut out = vec![9.0; frames * 2];
    mixer.render(&mut out);
    let (left, right): (Vec<f32>, Vec<f32>) = out.chunks_exact(2).map(|frame| (frame[0], frame[1])).unzip();
    assert_eq!(left, right);
    left
}

fn close(got: &[f32], want: &[f32]) {
    assert_eq!(got.len(), want.len());
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert!((g - w).abs() < 1e-6, "frame {i}: {g} against {w}");
    }
}

/// One second of a looped tone.
fn second_of(tone: Tone) -> Vec<f32> {
    let mut mixer = Mixer::new(RATE);
    mixer.play(Play::new(&Sound::tone(tone)).looped(true));
    render(&mut mixer, RATE as usize)
}

/// The level of a triangle that is `step` 64ths of a period in: it starts in the middle
/// going up through 32 levels from -1 to 1, and holds each end for two steps.
fn triangle_level(step: u64) -> f32 {
    let from_the_bottom = (step + 16) % 64;
    let level = if from_the_bottom < 32 { from_the_bottom } else { 63 - from_the_bottom };
    (2.0 * level as f32 - 31.0) / 31.0
}

/// Bit 0 of the 15-bit register on each of `clocks` clocks from 1: on a clock, bit 0 xor
/// bit `tap` comes in at the top.
fn register_run(tap: u32, clocks: usize) -> Vec<bool> {
    let mut register = 1u16;
    let run = (0..clocks).map(|_| {
        let bit = register & 1 == 1;
        register = (register >> 1) | (((register ^ (register >> tap)) & 1) << 14);
        bit
    });
    run.collect()
}

const SHAPE: Envelope = Envelope { attack: 0.01, decay: 0.05, sustain: 0.5, release: 0.1 };
const ATTACK: usize = 480;
const DECAY: usize = 2_400;
const RELEASE: usize = 4_800;
/// A frame of a note under `SHAPE` on which it is at its sustain level.
const SUSTAIN: usize = ATTACK + DECAY + 1_000;

/// The level of `SHAPE` on frame `n` of a note let go on frame `off`.
fn shape_level(n: usize, off: usize) -> f64 {
    let held = |n: usize| match n {
        n if n < ATTACK => n as f64 / ATTACK as f64,
        n if n < ATTACK + DECAY => 1.0 - 0.5 * (n - ATTACK) as f64 / DECAY as f64,
        _ => 0.5,
    };
    match n {
        n if n < off => held(n),
        n if n < off + RELEASE => held(off) * (1.0 - (n - off) as f64 / RELEASE as f64),
        _ => 0.0,
    }
}

const HELD: usize = 9_600;
/// The frame on which a note under `SHAPE` held for `HELD` frames is let go.
const OFF: usize = ATTACK + DECAY + HELD;

/// `SHAPE` on each frame of a note held for `HELD` frames, and for 100 frames after it.
fn held_note() -> Vec<f32> {
    (0..OFF + RELEASE + 100).map(|n| shape_level(n, OFF) as f32).collect()
}

/// A pulse that is always up, so what comes out is the envelope alone.
fn steady() -> Sound {
    Sound::tone(Tone::pulse(1.0))
}

/// A note under `SHAPE` that sounds until it is let go.
fn looped() -> Play {
    Play::new(&steady()).looped(true).envelope(SHAPE)
}

/// `frames` frames of hold, in the seconds a `Play` takes.
fn hold_of(frames: usize) -> f32 {
    frames as f32 / RATE as f32
}

/// A recording of one note 24,000 frames long, and its samples.
fn recording() -> (Sound, Vec<f32>) {
    let samples: Vec<f32> = (0..24_000).map(|n| 0.5 * (n as f32 * 0.01).sin() + 0.25 * (n as f32 * 0.037).sin()).collect();
    (Sound::from_samples(RATE, 1, samples.clone()).unwrap(), samples)
}

/// The recording at note 72, which reads every other sample of it.
fn an_octave_up() -> (Sound, Vec<f32>) {
    let (sound, samples) = recording();
    (sound, samples.iter().step_by(2).copied().collect())
}

/// A quarter pulse at 440 Hz, and a second of it.
fn quarter_pulse() -> (Tone, Vec<f32>) {
    let tone = Tone::pulse(0.25).hertz(440.0);
    (tone, second_of(tone))
}

/// A note under `SHAPE` played for 1,000 frames, paused for `frames` and played again:
/// the 3,000 frames after the pause, and the frame of the note that the pause held it on.
fn after_a_pause_of(frames: usize) -> (Vec<f32>, usize, Mixer, VoiceId) {
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(looped());
    render(&mut mixer, 1_000);
    mixer.apply(Command::Pause { id: voice, on: true });
    let fading = render(&mut mixer, frames);
    let at_rest = fading.iter().position(|sample| *sample == 0.0).unwrap() + 1;
    assert_eq!(fading[at_rest..], vec![0.0; frames - at_rest]);
    mixer.apply(Command::Pause { id: voice, on: false });
    (render(&mut mixer, 3_000), 1_000 + at_rest, mixer, voice)
}

#[test]
fn each_pulse_duty_matches_its_reference() {
    for (duty, up) in [(0.125, 6_000), (0.25, 12_000), (0.5, 24_000), (0.75, 36_000)] {
        let want: Vec<f32> = (0..RATE as u64).map(|n| if n * 440 % 48_000 < up { 1.0 } else { -1.0 }).collect();
        assert_eq!(second_of(Tone::pulse(duty).hertz(440.0)), want, "duty {duty}");
    }
    assert_eq!(second_of(Tone::pulse(0.0).hertz(440.0)), vec![-1.0; RATE as usize]);
    assert_eq!(second_of(Tone::pulse(1.0).hertz(440.0)), vec![1.0; RATE as usize]);
    assert_eq!(second_of(Tone::pulse(f32::NAN).hertz(440.0)), second_of(Tone::pulse(0.5).hertz(440.0)));
}

#[test]
fn note_69_is_440_hertz_and_an_octave_halves_or_doubles_it() {
    assert_eq!(Tone::pulse(0.5).note(69.0).hertz, 440.0);
    assert_eq!(Tone::pulse(0.5).note(57.0).hertz, 220.0);
    assert!((Tone::pulse(0.5).hertz - 261.625_58).abs() < 1e-3, "a pulse starts at middle C");
    assert_eq!(second_of(Tone::pulse(0.25).note(69.0)), second_of(Tone::pulse(0.25).hertz(440.0)));
}

#[test]
fn a_tone_holds_no_samples_and_has_no_length() {
    let tone = Sound::tone(Tone::pulse(0.5));
    assert_eq!((tone.rate(), tone.channels(), tone.frames(), tone.memory(), tone.seconds(), tone.streamed()), (0, 1, 0, 0, 0.0, false));
}

#[test]
fn a_tone_played_an_octave_up_sounds_at_twice_its_frequency() {
    let (tone, whole) = quarter_pulse();
    let mut mixer = Mixer::new(RATE);
    mixer.play(Play::new(&Sound::tone(tone.hertz(220.0))).looped(true).note(72.0));
    assert_eq!(render(&mut mixer, RATE as usize), whole);
}

#[test]
fn renders_of_any_length_join_up_into_the_one_wave() {
    let (tone, whole) = quarter_pulse();
    let mut mixer = Mixer::new(RATE);
    mixer.play(Play::new(&Sound::tone(tone)).looped(true));
    let mut pieces = Vec::new();
    for frames in [1, 7, 1_024, 513, 3, 20_000, 26_452] {
        pieces.extend(render(&mut mixer, frames));
    }
    assert_eq!(pieces, whole);
}

#[test]
fn a_change_of_pitch_goes_on_from_the_phase_the_voice_has_reached() {
    let (tone, whole) = quarter_pulse();
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(Play::new(&Sound::tone(tone)).looped(true));
    assert_eq!(render(&mut mixer, 600), whole[..600]);
    mixer.apply(Command::SetPitch { id: voice, pitch: 2.0 });
    let half_a_period = 24_000;
    let want: Vec<f32> = (0..2_400u64).map(|n| if (half_a_period + n * 880) % 48_000 < 12_000 { 1.0 } else { -1.0 }).collect();
    assert_eq!(render(&mut mixer, 2_400), want);
    assert_eq!(mixer.position(voice), Some(0.0), "a tone has no frames to be at");
}

#[test]
fn volume_and_pan_apply_to_a_tone_as_to_a_recording() {
    let (tone, whole) = quarter_pulse();
    let mut mixer = Mixer::new(RATE);
    mixer.play(Play::new(&Sound::tone(tone)).looped(true).volume(0.5).pan(-1.0));
    let mut out = vec![0.0; 2_000];
    mixer.render(&mut out);
    for (frame, want) in out.chunks_exact(2).zip(&whole) {
        assert_eq!(frame, [want * 0.5, 0.0]);
    }
}

#[test]
fn the_triangle_steps_through_32_levels() {
    let want: Vec<f32> = (0..RATE as u64).map(|n| triangle_level(n * 110 % 48_000 * 64 / 48_000)).collect();
    let got = second_of(Tone::triangle().hertz(110.0));
    assert_eq!(got, want);

    let mut levels: Vec<f32> = got.clone();
    levels.sort_by(f32::total_cmp);
    levels.dedup();
    assert_eq!(levels.len(), 32);
    assert_eq!((levels[0], levels[31]), (-1.0, 1.0));
    for pair in levels.windows(2) {
        assert!((pair[1] - pair[0] - 2.0 / 31.0).abs() < 1e-6, "the levels are evenly spaced: {pair:?}");
    }
}

#[test]
fn the_triangle_starts_just_above_the_middle_and_rises() {
    let got = second_of(Tone::triangle().hertz(110.0));
    assert_eq!(got[0], 1.0 / 31.0);
    assert!(got[..109].windows(2).all(|pair| pair[1] >= pair[0]), "it rises for its first quarter");
}

#[test]
fn noise_follows_the_shift_register() {
    for (short, tap, period) in [(false, 1, 32_767), (true, 6, 93)] {
        let run = register_run(tap, period * 2 + 1);
        assert_eq!(run[..period], run[period..period * 2], "the register repeats after {period} clocks");
        let mut register = 1u16;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..period {
            assert!(seen.insert(register), "and not sooner");
            register = (register >> 1) | (((register ^ (register >> tap)) & 1) << 14);
        }
        assert_eq!(register, 1);

        let tone = Tone { wave: Wave::Noise { short }, hertz: 4_000.0 };
        let want: Vec<f32> = (0..RATE as usize).map(|n| if run[n * 4_000 / 48_000 % period] { -1.0 } else { 1.0 }).collect();
        assert_eq!(second_of(tone), want, "short {short}");
    }
    assert_eq!(Tone::noise(4_000.0), Tone { wave: Wave::Noise { short: false }, hertz: 4_000.0 });
    assert_eq!(Tone::short_noise(4_000.0), Tone { wave: Wave::Noise { short: true }, hertz: 4_000.0 });
}

#[test]
fn long_noise_clocked_once_a_frame_goes_round_its_whole_run() {
    let run = register_run(1, 32_767);
    let mut mixer = Mixer::new(RATE);
    mixer.play(Play::new(&Sound::tone(Tone::noise(48_000.0))).looped(true));
    let got = render(&mut mixer, 32_767 * 2 + 10);
    let want: Vec<f32> = (0..got.len()).map(|n| if run[n % 32_767] { -1.0 } else { 1.0 }).collect();
    assert_eq!(got, want);
}

#[test]
fn an_envelope_rises_holds_and_releases() {
    let want = held_note();
    assert_eq!((want[ATTACK], want[ATTACK + DECAY], want[OFF], want[OFF + RELEASE - 1] > 0.0, want[OFF + RELEASE]), (1.0, 0.5, 0.5, true, 0.0));

    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(Play::new(&steady()).envelope(SHAPE).hold(hold_of(HELD)));
    close(&render(&mut mixer, OFF + RELEASE - 1), &want[..OFF + RELEASE - 1]);
    assert!(mixer.is_playing(voice), "the last frame of the release is still to come");
    close(&render(&mut mixer, 101), &want[OFF + RELEASE - 1..]);
    assert!(!mixer.is_playing(voice) && mixer.active() == 0, "the voice is freed when its release has run out");
}

#[test]
fn an_envelope_does_not_move_with_how_a_render_is_cut_up() {
    let mut mixer = Mixer::new(RATE);
    mixer.play(Play::new(&steady()).envelope(SHAPE).hold(hold_of(HELD)));
    let mut pieces = Vec::new();
    for frames in [1, 479, 1, 2_399, 2, 1_024, 8_574, 4_799, 1, 100] {
        pieces.extend(render(&mut mixer, frames));
    }
    close(&pieces, &held_note());
}

#[test]
fn a_looped_pulse_under_an_envelope_has_each_sample_on_the_envelopes_line() {
    let want = held_note();
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(Play::new(&Sound::tone(Tone::pulse(0.5).hertz(440.0))).looped(true).envelope(SHAPE).hold(hold_of(HELD)));
    let got = render(&mut mixer, want.len());
    let wave = second_of(Tone::pulse(0.5).hertz(440.0));
    let shaped: Vec<f32> = want.iter().zip(&wave).map(|(level, sample)| level * sample).collect();
    close(&got, &shaped);
    assert!(!mixer.is_playing(voice));
}

#[test]
fn a_tone_given_no_envelope_or_hold_sounds_a_quarter_second_and_falls_over_5_ms() {
    let (quarter_second, fall) = (12_000, 240);
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(Play::new(&steady()));
    let got = render(&mut mixer, quarter_second + fall + 10);
    let want: Vec<f32> = (0..got.len()).map(|n| if n < quarter_second { 1.0 } else { (1.0 - (n - quarter_second) as f32 / fall as f32).max(0.0) }).collect();
    close(&got, &want);
    assert!(!mixer.is_playing(voice));
}

#[test]
fn an_envelope_passes_over_parts_of_no_length_and_brings_levels_into_range() {
    let mut mixer = Mixer::new(RATE);
    mixer.play(Play::new(&steady()).envelope(Envelope { attack: f32::NAN, decay: -1.0, sustain: 7.0, release: 0.0 }).hold(hold_of(4)));
    assert_eq!(render(&mut mixer, 6), [1.0, 1.0, 1.0, 1.0, 0.0, 0.0]);
    assert_eq!(mixer.active(), 0);
}

#[test]
fn note_60_plays_a_recording_as_it_is_and_note_72_at_twice_the_speed() {
    let (sample, samples) = recording();
    let mut mixer = Mixer::new(RATE);
    mixer.play(Play::new(&sample).note(60.0));
    assert_eq!(render(&mut mixer, 24_000), samples);

    let (sample, twice) = an_octave_up();
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(Play::new(&sample).note(72.0));
    assert_eq!(render(&mut mixer, 12_000), twice);
    assert!(!mixer.is_playing(voice));
    assert_eq!((Play::new(&sample).note(72.0).pitch, Play::new(&sample).note(48.0).pitch), (2.0, 0.5));
    assert!((Play::new(&sample).note(67.0).pitch - 1.498_307).abs() < 1e-6, "seven semitones up is a fifth");
}

#[test]
fn a_sample_voice_takes_a_note_and_an_envelope() {
    let (sample, twice) = an_octave_up();
    let held = 2_400;
    let off = ATTACK + DECAY + held;
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(Play::new(&sample).note(72.0).envelope(SHAPE).hold(hold_of(held)));
    let got = render(&mut mixer, off + RELEASE + 10);
    let want: Vec<f32> = (0..got.len()).map(|n| twice[n] * shape_level(n, off) as f32).collect();
    close(&got, &want);
    assert!(!mixer.is_playing(voice), "the release ended the voice before the recording did");
}

#[test]
fn a_recording_that_ends_before_its_envelope_ends_the_voice() {
    let (sample, twice) = an_octave_up();
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(Play::new(&sample).note(72.0).envelope(SHAPE));
    let got = render(&mut mixer, 12_010);
    let want: Vec<f32> = (0..got.len()).map(|n| if n < 12_000 { twice[n] * shape_level(n, usize::MAX) as f32 } else { 0.0 }).collect();
    close(&got, &want);
    assert!(!mixer.is_playing(voice));
}

#[test]
fn a_looped_recording_goes_round_under_its_envelope_until_its_note_is_let_go() {
    let (sample, twice) = an_octave_up();
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(Play::new(&sample).note(72.0).looped(true).envelope(SHAPE));
    let off = 15_000;
    close(&render(&mut mixer, off), &(0..off).map(|n| twice[n % 12_000] * shape_level(n, usize::MAX) as f32).collect::<Vec<_>>());
    mixer.apply(Command::Stop { id: voice });
    close(&render(&mut mixer, RELEASE + 10), &(off..off + RELEASE + 10).map(|n| twice[n % 12_000] * shape_level(n, off) as f32).collect::<Vec<_>>());
    assert!(!mixer.is_playing(voice));
}

#[test]
fn a_recording_with_no_envelope_or_hold_still_stops_over_5_ms() {
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(Play::new(&Sound::from_samples(RATE, 1, vec![1.0; 100]).unwrap()).looped(true));
    render(&mut mixer, 100);
    mixer.apply(Command::Stop { id: voice });
    let got = render(&mut mixer, 250);
    assert!(got[238] > 0.0 && got[240] == 0.0 && !mixer.is_playing(voice), "{:?}", &got[230..245]);
}

#[test]
fn a_stopped_chip_voice_releases_instead_of_fading() {
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(looped());
    close(&render(&mut mixer, SUSTAIN), &(0..SUSTAIN).map(|n| shape_level(n, usize::MAX) as f32).collect::<Vec<_>>());
    mixer.apply(Command::Stop { id: voice });
    let got = render(&mut mixer, RELEASE - 1);
    close(&got, &(SUSTAIN..SUSTAIN + RELEASE - 1).map(|n| shape_level(n, SUSTAIN) as f32).collect::<Vec<_>>());
    assert!((got[240] - 0.475).abs() < 1e-6, "5 ms in it has fallen a twentieth of the way");
    assert!(mixer.is_playing(voice));
    assert_eq!(render(&mut mixer, 5)[1..], [0.0; 4]);
    assert!(!mixer.is_playing(voice) && mixer.active() == 0, "the voice is freed after its release");
}

#[test]
fn a_voice_stopped_in_its_attack_falls_from_the_level_it_reached_and_a_second_stop_changes_nothing() {
    let in_the_attack = 120;
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(looped());
    render(&mut mixer, in_the_attack);
    mixer.apply(Command::Stop { id: voice });
    let first = render(&mut mixer, 1_000);
    mixer.apply(Command::Stop { id: voice });
    let rest = render(&mut mixer, RELEASE - 1_000 + 5);
    let got = [first, rest].concat();
    assert_eq!(got[0], 0.25);
    close(&got, &(in_the_attack..in_the_attack + RELEASE + 5).map(|n| shape_level(n, in_the_attack) as f32).collect::<Vec<_>>());
    assert!(!mixer.is_playing(voice));
}

#[test]
fn stopping_a_bus_or_everything_lets_each_note_go_and_leaves_other_buses_alone() {
    for all in [false, true] {
        let mut mixer = Mixer::new(RATE);
        let music = mixer.play(looped().bus(Bus::Music));
        let effect = mixer.play(looped().bus(Bus::Effects));
        render(&mut mixer, SUSTAIN);
        mixer.apply(if all { Command::StopAll } else { Command::StopBus { bus: Bus::Music } });
        let got = render(&mut mixer, RELEASE);
        let effect_off = if all { SUSTAIN } else { usize::MAX };
        close(&got, &(SUSTAIN..SUSTAIN + RELEASE).map(|n| (shape_level(n, SUSTAIN) + shape_level(n, effect_off)) as f32).collect::<Vec<_>>());
        render(&mut mixer, 1);
        assert_eq!((mixer.is_playing(music), mixer.is_playing(effect)), (false, !all));
    }
}

#[test]
fn a_fade_out_to_nothing_cuts_a_note_short() {
    let mut mixer = Mixer::new(RATE);
    let voice = mixer.play(looped());
    render(&mut mixer, SUSTAIN);
    mixer.apply(Command::FadeOut { id: voice, seconds: 0.0, curve: Fade::Linear });
    let got = render(&mut mixer, 250);
    assert!(got[238] > 0.0 && got[240] == 0.0 && !mixer.is_playing(voice), "{:?}", &got[230..245]);
}

#[test]
fn a_voice_started_on_a_paused_bus_begins_its_envelope_when_the_pause_ends() {
    let mut mixer = Mixer::new(RATE);
    mixer.apply(Command::PauseBus { bus: Bus::Effects, on: true });
    mixer.play(looped());
    assert_eq!(render(&mut mixer, 5_000), [0.0; 5_000]);
    mixer.apply(Command::PauseBus { bus: Bus::Effects, on: false });
    let got = render(&mut mixer, 5_000);
    let faded_in = 250;
    close(&got[faded_in..], &(faded_in..5_000).map(|n| shape_level(n, usize::MAX) as f32).collect::<Vec<_>>());
}

#[test]
fn a_paused_voice_holds_its_envelope_where_it_came_to_rest_however_long_the_pause() {
    let (got, resumed_at, ..) = after_a_pause_of(300);
    assert!((239..=242).contains(&(resumed_at - 1_000)), "a pause fades over 5 ms: {}", resumed_at - 1_000);
    let faded_in = 250;
    close(&got[faded_in..], &(resumed_at + faded_in..resumed_at + 3_000).map(|n| shape_level(n, usize::MAX) as f32).collect::<Vec<_>>());
    assert_eq!(got, after_a_pause_of(40_000).0);
}

#[test]
fn a_voice_stopped_while_it_is_paused_is_cut_and_stays_silent_when_the_pause_ends() {
    let (_, _, mut mixer, voice) = after_a_pause_of(300);
    mixer.apply(Command::Pause { id: voice, on: true });
    render(&mut mixer, 500);
    mixer.apply(Command::Stop { id: voice });
    render(&mut mixer, 1);
    assert!(!mixer.is_playing(voice) && mixer.active() == 0);
    mixer.apply(Command::Pause { id: voice, on: false });
    assert_eq!(render(&mut mixer, 100), [0.0; 100]);
}

#[test]
fn an_envelope_at_nothing_silences_what_the_voice_sends_to_the_reverb() {
    let mut mixer = Mixer::new(RATE);
    mixer.apply(Command::Reverb { amount: 0.5, seconds: 1.0 });
    mixer.play(Play::new(&steady()).looped(true).envelope(Envelope { attack: 0.0, decay: 0.0, sustain: 0.0, release: 0.0 }));
    assert_eq!(render(&mut mixer, 20_000), vec![0.0; 20_000]);
    mixer.play(Play::new(&steady()).looped(true).volume(0.25));
    let mut out = vec![0.0; 40_000];
    mixer.render(&mut out);
    assert!(out.iter().any(|sample| (sample - 0.25).abs() > 0.01), "at a level of 1 the room adds to it");
}

#[test]
fn a_voice_in_its_release_may_be_stolen_like_any_other() {
    let mut mixer = Mixer::new(RATE);
    let first = mixer.play(looped());
    mixer.apply(Command::Stop { id: first });
    for _ in 0..MAX_VOICES {
        mixer.play(looped());
    }
    assert!(!mixer.is_playing(first) && mixer.active() == MAX_VOICES);
}

/// What chip voices and envelopes cost (SPEC.md section 19.5). Run it in a release build:
/// `cargo test --release --test chip -- --ignored --nocapture cost`. Each time is the
/// median of five batches after a warm-up batch, and beside it the quietest stretch of
/// any batch, which is the number to read on a machine that is doing other work.
#[test]
#[ignore = "a measurement, not a check"]
fn cost() {
    use std::time::Instant;

    fn measure(mut stretch: impl FnMut() -> f64) -> (f64, f64) {
        let mut least = f64::INFINITY;
        let mut batch = |least: &mut f64| {
            let times: Vec<f64> = (0..64).map(|_| stretch()).collect();
            *least = times.iter().copied().fold(*least, f64::min);
            times.iter().sum::<f64>() / 64.0
        };
        let mut warm_up = f64::INFINITY;
        batch(&mut warm_up);
        let mut batches: Vec<f64> = (0..5).map(|_| batch(&mut least)).collect();
        batches.sort_by(f64::total_cmp);
        (batches[2], least)
    }

    /// Microseconds for a block of 512 frames with 64 voices, each a little apart in
    /// pitch and in pan.
    fn block(what: &str, play: impl Fn(usize) -> Play) {
        let mut mixer = Mixer::new(RATE);
        for voice in 0..MAX_VOICES {
            mixer.play(play(voice).looped(true).pan(voice as f32 / 32.0 - 1.0));
        }
        let mut out = vec![0.0; 512 * 2];
        let (median, least) = measure(|| {
            let start = Instant::now();
            for _ in 0..32 {
                mixer.render(&mut out);
            }
            start.elapsed().as_secs_f64() * 1e6 / 32.0
        });
        assert_eq!(mixer.active(), MAX_VOICES);
        assert!(out.iter().any(|&sample| sample != 0.0));
        println!("cost: 64 {what}, a block of 512 frames: {median:.2} us (quietest stretch {least:.2} us), {:.3} us a voice", median / 64.0);
    }

    let recorded = {
        let mut seed = 0x2545_f491u32;
        let samples = (0..RATE * 2).map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 8) as f32 / 8_388_608.0 - 1.0
        });
        Sound::from_samples(RATE, 2, samples.collect()).unwrap()
    };
    let decoded = |voice: usize| Play::new(&recorded).volume(0.02).pitch(1.0 + voice as f32 * 0.01);
    let falling = Envelope { attack: 0.0, decay: 600.0, sustain: 0.5, release: 0.1 };
    let tone = |tone: Tone| move |voice: usize| Play::new(&Sound::tone(tone)).volume(0.02).note(36.0 + voice as f32);

    block("decoded voices", decoded);
    block("decoded voices under an envelope", |voice| decoded(voice).envelope(falling));
    block("pulse voices", tone(Tone::pulse(0.25)));
    block("triangle voices", tone(Tone::triangle()));
    block("noise voices", tone(Tone::noise(4_000.0)));
    block("short noise voices", tone(Tone::short_noise(4_000.0)));
    block("pulse voices under an envelope", |voice| tone(Tone::pulse(0.25))(voice).envelope(falling));
}
