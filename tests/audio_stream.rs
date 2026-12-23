//! Streamed sounds (SPEC.md section 16.2): an Ogg Vorbis file that is
//! decoded while it plays. No sound device is opened. A case plays one file twice on a
//! mixer rendered offline, decoded whole and streamed, and the two renders must hold the
//! same samples, bit for bit.

#![cfg(feature = "ogg")]

use voidlith::audio::{Audio, AudioOutput, Bus, Command, Feeder, Mixer, VoiceId};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;

const RATE: u32 = 48_000;
const TICK: usize = RATE as usize / 60;
const RAMP_FRAMES: usize = RATE as usize * 5 / 1000;

const CHORD: &str = "tests/assets/chord.ogg";
const SIDES: &str = "tests/assets/sides.ogg";
const SHAFT: &str = "assets/hourglass/music/shaft.ogg";
const THUNDER: &str = "assets/hourglass/sfx/thunder.ogg";

fn bytes(path: &str) -> Vec<u8> {
    std::fs::read(format!("{}/{path}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn both(path: &str) -> [Sound; 2] {
    let bytes = bytes(path);
    let [decoded, streamed] = [Sound::from_ogg(&bytes).unwrap(), Sound::stream_ogg(&bytes).unwrap()];
    assert!(streamed.streamed() && !decoded.streamed());
    assert_eq!((streamed.rate(), streamed.channels(), streamed.frames()), (decoded.rate(), decoded.channels(), decoded.frames()), "{path}");
    [decoded, streamed]
}

struct Desk {
    audio: Audio,
    output: AudioOutput,
    heard: Vec<f32>,
}

impl Desk {
    fn new(rate: u32) -> Desk {
        let (audio, output) = Audio::offline(rate);
        Desk { audio, output, heard: Vec::new() }
    }

    fn render(&mut self, frames: usize) {
        let at = self.heard.len();
        self.heard.resize(at + frames * 2, 9.0);
        self.output.render(&mut self.heard[at..]);
    }

    fn run(&mut self, ticks: usize) {
        for _ in 0..ticks {
            self.audio.update();
            self.render(TICK);
        }
    }
}

fn heard(sound: &Sound, script: impl Fn(&mut Desk, &Sound)) -> Vec<f32> {
    let mut desk = Desk::new(RATE);
    script(&mut desk, sound);
    desk.heard
}

fn write_audio_proof(name: &str, heard: &[f32]) {
    if let Ok(dir) = std::env::var("VOIDLITH_AUDIO_PROOF") {
        let bytes: Vec<u8> = heard.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        std::fs::write(format!("{dir}/{name}.f32"), bytes).unwrap();
    }
}

#[track_caller]
fn assert_same(streamed: &[f32], decoded: &[f32], what: &str) {
    assert_eq!(streamed.len(), decoded.len(), "{what}");
    if let Some(at) = (0..streamed.len()).find(|&i| streamed[i].to_bits() != decoded[i].to_bits()) {
        panic!("{what}: sample {at} (frame {}) is {} streamed and {} decoded", at / 2, streamed[at], decoded[at]);
    }
}

#[track_caller]
fn assert_stream_matches_decoded(path: &str, script: impl Fn(&mut Desk, &Sound)) -> Vec<f32> {
    let [decoded, streamed] = both(path);
    let (want, got) = (heard(&decoded, &script), heard(&streamed, &script));
    assert!(want.iter().any(|&s| s != 0.0), "{path}: the decoded render is silence, which proves nothing");
    assert_same(&got, &want, path);
    want
}

#[test]
fn streamed_and_decoded_give_the_same_samples() {
    for (path, ticks_to_end) in [(CHORD, 26), (SIDES, 14), (SHAFT, 1254)] {
        let plain = assert_stream_matches_decoded(path, |desk, sound| {
            let voice = desk.audio.play(sound);
            desk.run(ticks_to_end);
            assert!(!desk.output.mixer().is_playing(voice), "{path} has ended");
        });
        assert!(plain[plain.len() - 2 * TICK..].iter().all(|&s| s == 0.0), "{path}: silence after its end");

        let part = ticks_to_end.min(150);
        assert_stream_matches_decoded(path, |desk, sound| {
            desk.audio.play(Play::new(sound).pitch(1.3).pan(-0.4).volume(0.6));
            desk.run(part);
        });
        assert_stream_matches_decoded(path, |desk, sound| {
            desk.audio.play(Play::new(sound).pitch(0.37).lowpass(900.0).fade_in(0.05));
            desk.run(part);
        });
        assert_stream_matches_decoded(path, |desk, sound| {
            desk.audio.play(Play::new(sound).pitch(16.0));
            desk.run(part.min(60));
        });

        assert_stream_matches_decoded(path, |desk, sound| {
            desk.audio.set_reverb(0.5, 1.5);
            desk.audio.set_bus_reverb(Bus::Effects, 0.8);
            let voice = desk.audio.play(Play::new(sound).looped(true));
            desk.run(5);
            desk.audio.set_pitch(voice, 0.8);
            desk.audio.set_pan(voice, 0.7);
            desk.run(5);
            desk.audio.set_lowpass(voice, 2_000.0);
            desk.audio.set_volume(voice, 0.5);
            desk.run(5);
            desk.audio.fade_out(voice, 0.1);
            desk.run(30);
            assert!(!desk.output.mixer().is_playing(voice));
        });
    }

    let file = bytes(SHAFT);
    let [decoded, streamed] = both(SHAFT);
    assert_eq!(decoded.memory(), decoded.frames() * 2 * 4);
    assert!(streamed.memory() >= file.len() * 9 / 10 && streamed.memory() <= file.len() * 11 / 10, "{} bytes held for a file of {}", streamed.memory(), file.len());
}

#[test]
fn a_streamed_loop_crosses_its_seam_with_no_gap() {
    for pitch in [1.0, 0.7, 1.5] {
        let frames = (2_000.0 + 5.0 * 6_820.0) / (pitch * 22_050.0 / RATE as f32);
        let heard = assert_stream_matches_decoded(CHORD, |desk, sound| {
            desk.audio.play(Play::new(sound).loop_between(2_000, 9_000).pitch(pitch));
            desk.run(frames as usize / TICK + 2);
        });
        write_audio_proof(&format!("streamed-loop-pitch-{pitch}"), &heard);
    }

    let [decoded, streamed] = both(CHORD);
    let mut once = Desk::new(22_050);
    once.audio.play(&decoded);
    once.render(8_820);
    let frame = |heard: &[f32], at: usize| heard[at * 2];
    let mut looped = Desk::new(22_050);
    looped.audio.play(Play::new(&streamed).loop_between(2_000, 9_000));
    for _ in 0..(8_820 + 5 * 6_820) / 367 + 1 {
        looped.audio.update();
        looped.render(367);
    }
    assert_same(&looped.heard[..8_820 * 2], &once.heard, "the first time through");
    for round in 0..5 {
        let at = 8_820 + round * 6_820;
        assert_same(&looped.heard[at * 2..(at + 6_820) * 2], &once.heard[2_000 * 2..], &format!("round {round}"));
        assert_eq!((frame(&looped.heard, at - 1), frame(&looped.heard, at)), (frame(&once.heard, 8_819), frame(&once.heard, 2_000)), "the seam of round {round}");
    }

    let loops: [(&str, fn(&Sound) -> Play); 9] = [
        (SIDES, |s| Play::new(s).looped(true).pitch(1.5)),
        (CHORD, |s| Play::new(s).loop_from(8_000)),
        (SIDES, |s| Play::new(s).loop_between(100, 356)),
        (SIDES, |s| Play::new(s).loop_between(4_000, 8_096).pitch(0.9)),
        (SIDES, |s| Play::new(s).loop_between(4_000, 8_097).pitch(1.1)),
        (CHORD, |s| Play::new(s).loop_between(4_000, 4_001)),
        (SIDES, |s| Play::new(s).loop_between(3_000, 3_003).pitch(16.0)),
        (CHORD, |s| Play::new(s).loop_between(9_000, 2_000)),
        (SIDES, |s| Play::new(s).loop_between(5, 1_000_000).pitch(2.0)),
    ];
    for (path, play) in loops {
        assert_stream_matches_decoded(path, |desk, sound| {
            desk.audio.play(play(sound));
            desk.run(90);
        });
    }

    assert_stream_matches_decoded(SHAFT, |desk, sound| {
        desk.audio.play_music(Play::new(sound).loop_from(44_100 * 14), 0.5);
        desk.run(60 * 36);
    });
}

struct DamagedPage {
    file: Vec<u8>,
    frames_it_states: usize,
}

/// Bit 1 of an audio packet's first byte is its block size, in a file with two modes.
const BLOCK_SIZE_BIT: u8 = 1 << 1;
const LONG_BLOCK: usize = 2_048;

fn with_another_block_size_in_the_second_packet(path: &str) -> DamagedPage {
    let mut file = bytes(path);
    let pages: Vec<usize> = (0..file.len() - 4).filter(|&at| &file[at..at + 4] == b"OggS").collect();
    let (first_page_of_sound, next_page) = (pages[2], pages[3]);
    let lacing = &file[first_page_of_sound + 27..][..file[first_page_of_sound + 26] as usize];
    let first_packet = first_page_of_sound + 27 + lacing.len();
    let first_packet_segments = lacing.iter().position(|&length| length < 255).unwrap() + 1;
    let second_packet = first_packet + lacing[..first_packet_segments].iter().map(|&length| length as usize).sum::<usize>();
    file[second_packet] ^= BLOCK_SIZE_BIT;
    let checksum_at = first_page_of_sound + 22..first_page_of_sound + 26;
    file[checksum_at.clone()].fill(0);
    let checksum = file[first_page_of_sound..next_page].iter().fold(0u32, |sum, &byte| (0..8).fold(sum ^ (byte as u32) << 24, |sum, _| if sum >> 31 == 1 { sum << 1 ^ 0x04c1_1db7 } else { sum << 1 }));
    file[checksum_at].copy_from_slice(&checksum.to_le_bytes());
    let frames_it_states = u64::from_le_bytes(file[first_page_of_sound + 6..first_page_of_sound + 14].try_into().unwrap()) as usize;
    DamagedPage { file, frames_it_states }
}

#[test]
fn a_loop_past_damage_lands_on_its_own_frame() {
    const LOOP: std::ops::Range<usize> = 50_000..150_000;
    let page = with_another_block_size_in_the_second_packet(THUNDER);
    assert!(Sound::from_ogg(&page.file).is_err());
    let damaged = Sound::stream_ogg(&page.file).unwrap();
    let [clean, _] = both(THUNDER);
    assert_eq!((damaged.rate(), damaged.frames()), (clean.rate(), clean.frames()));
    let mut once = Desk::new(clean.rate());
    once.audio.play(&clean);
    once.render(clean.frames());

    let mut looped = Desk::new(damaged.rate());
    looped.audio.play(Play::new(&damaged).loop_between(LOOP.start, LOOP.end));
    for _ in 0..(LOOP.end + 2 * LOOP.len()) / 367 + 1 {
        looped.audio.update();
        looped.render(367);
    }
    let silent_frames = looped.heard.iter().position(|&s| s != 0.0).unwrap() / 2;
    assert!((page.frames_it_states..=page.frames_it_states + LONG_BLOCK).contains(&silent_frames), "{silent_frames} frames are silent: the damaged page and the packet after it");
    assert!(silent_frames < LOOP.start && once.heard[..silent_frames * 2].iter().any(|&s| s != 0.0), "and they are not silent in the file");
    assert_same(&looped.heard[silent_frames * 2..LOOP.end * 2], &once.heard[silent_frames * 2..LOOP.end * 2], "after the damage");
    for round in 0..2 {
        let at = LOOP.end + round * LOOP.len();
        assert_same(&looped.heard[at * 2..(at + LOOP.len()) * 2], &once.heard[LOOP.start * 2..LOOP.end * 2], &format!("round {round}"));
    }
}

#[test]
fn a_paused_stream_keeps_its_place() {
    let [decoded, streamed] = both(SHAFT);
    let script = |desk: &mut Desk, sound: &Sound| {
        let music = desk.audio.play_music(sound, 0.0);
        desk.run(120);
        desk.audio.pause_bus(Bus::Music);
        desk.run(1);
        let held = desk.output.mixer().position(music).unwrap();
        desk.run(180);
        assert_eq!(desk.output.mixer().position(music), Some(held), "a paused voice holds its place");
        assert_eq!(desk.audio.streams(), usize::from(sound.streamed()), "and its stream waits for it");
        desk.audio.resume_bus(Bus::Music);
        let resumed = desk.heard.len() / 2;
        desk.run(60);
        assert_eq!(desk.output.mixer().underruns(), 0);
        (held, resumed)
    };
    let (mut with_decoded, mut with_streamed) = (Desk::new(RATE), Desk::new(RATE));
    let (want_held, _) = script(&mut with_decoded, &decoded);
    let (held, resumed) = script(&mut with_streamed, &streamed);
    assert_eq!(held, want_held);
    assert_same(&with_streamed.heard, &with_decoded.heard, "paused and resumed");
    write_audio_proof("streamed-pause-resume", &with_streamed.heard);

    let paused = &with_streamed.heard[(120 * TICK + RAMP_FRAMES + 1) * 2..resumed * 2];
    assert!(paused.iter().all(|&s| s == 0.0) && paused.len() > 2 * RATE as usize * 2);

    let mut unpaused = Desk::new(RATE);
    unpaused.audio.play_music(&streamed, 0.0);
    unpaused.run(240);
    let step = streamed.rate() as f64 / RATE as f64;
    let held_frame = (held / step).round() as usize;
    assert!((held_frame as f64 * step - held).abs() < 1e-6, "the place is a whole number of output frames in");
    let faded_in = RAMP_FRAMES + 2;
    let len = 60 * TICK - faded_in;
    assert_same(
        &with_streamed.heard[(resumed + faded_in) * 2..][..len * 2],
        &unpaused.heard[(held_frame + faded_in) * 2..][..len * 2],
        "after the pause against no pause",
    );
}

#[test]
fn a_dry_ring_is_silence_and_is_counted() {
    let [decoded, streamed] = both(SIDES);
    const HEARD: usize = 11_999;
    let mut desk = Desk::new(RATE);
    let voice = desk.audio.play(Play::new(&streamed).looped(true));
    for _ in 0..15 {
        desk.render(TICK);
    }
    let dry_at = desk.output.mixer().position(voice).unwrap();
    assert!((dry_at - 2_204.081_25).abs() < 1e-6, "it ran dry at frame {dry_at}");
    for _ in 15..60 {
        desk.render(TICK);
    }
    let dry = &desk.heard[HEARD * 2..];
    assert!(dry.iter().all(|&s| s == 0.0), "silence once the ring is dry");
    assert!(desk.heard[(HEARD - 1) * 2..HEARD * 2].iter().any(|&s| s != 0.0), "and sound up to there");
    assert_eq!(desk.output.mixer().underruns(), (RATE as usize - HEARD) as u64, "every frame that was missing is counted");
    assert!(desk.output.mixer().is_playing(voice), "the voice waits");
    assert_eq!(desk.output.mixer().position(voice), Some(dry_at), "at the frame it ran dry at");

    desk.run(120);
    assert_eq!(desk.output.mixer().underruns(), (RATE as usize - HEARD) as u64, "no more are missing");
    let want = heard(&decoded, |desk, sound| {
        desk.audio.play(Play::new(sound).looped(true));
        desk.run(60 + 120);
    });
    assert_same(&desk.heard[..HEARD * 2], &want[..HEARD * 2], "before it ran dry");
    assert_same(&desk.heard[RATE as usize * 2..], &want[HEARD * 2..][..120 * TICK * 2], "after it ran dry");
    write_audio_proof("starved-stream", &desk.heard);
}

#[test]
fn one_render_takes_no_more_than_the_ring_holds() {
    let [decoded, streamed] = both(SHAFT);
    let play = |sound: &Sound, pitch: f32| {
        let mut desk = Desk::new(RATE);
        desk.audio.play(Play::new(sound).pitch(pitch));
        for _ in 0..20 {
            desk.audio.update();
            desk.render(2_048);
        }
        (desk.heard, desk.output.mixer().underruns())
    };
    let (want, _) = play(&decoded, 11.5);
    let (got, underruns) = play(&streamed, 11.5);
    assert_same(&got, &want, "pitch 11.5 in buffers of 2,048 frames");
    assert_eq!(underruns, 0);

    let (got, underruns) = play(&streamed, 16.0);
    assert!(underruns > 0);
    let heard = got.as_chunks::<4_096>().0.iter().all(|buffer| buffer[..2_000].iter().any(|&s| s != 0.0) && buffer[3_200..].iter().all(|&s| s == 0.0));
    assert!(heard, "each buffer begins with sound and ends dry");
}

#[test]
fn a_bad_file_is_refused_as_from_ogg_refuses_it() {
    let (chord, sides) = (bytes(CHORD), bytes(SIDES));
    let chained = [chord.clone(), bytes("tests/assets/chord_again.ogg")].concat();
    let mut damaged = sides.clone();
    let middle = damaged.len() / 2;
    damaged[middle] ^= 0x55;
    let files: [(&str, &[u8]); 7] = [
        ("two files in one", &chained),
        ("a file cut in half", &chord[..chord.len() / 2]),
        ("a WAV file", &bytes("tests/assets/chord.wav")),
        ("a file with one damaged page", &damaged),
        ("the headers and no sound", &sides[..sides.len() / 8]),
        ("no bytes", &[]),
        ("text", b"OggS is how an Ogg file starts, and this is not one"),
    ];
    for (what, file) in files {
        let decoded = Sound::from_ogg(file).expect_err(what);
        let streamed = Sound::stream_ogg(file).expect_err(what);
        assert_eq!(streamed, decoded, "{what}");
        println!("{what}: {streamed}");
    }

    let mut audio = Audio::silent();
    let wav = format!("{}/tests/assets/chord.wav", env!("CARGO_MANIFEST_DIR"));
    let error = audio.load_stream("chord", &wav).unwrap_err();
    assert!(error.starts_with(&wav) && error.ends_with(&Sound::from_ogg(&bytes("tests/assets/chord.wav")).unwrap_err()), "{error}");
    assert!(audio.sound("chord").is_none());
    let loaded = audio.load_stream("chord", format!("{}/{CHORD}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    assert!(loaded.streamed() && audio.sound("chord").is_some_and(Sound::streamed));
}

#[test]
fn music_cross_fades_from_one_stream_to_another() {
    let script = |desk: &mut Desk, shaft: &Sound, sides: &Sound| {
        let old = desk.audio.play_music(shaft, 0.0);
        desk.run(60);
        let new = desk.audio.play_music(sides, 2.0);
        desk.run(1);
        assert_eq!(desk.output.mixer().active(), 2);
        assert_eq!(desk.audio.streams(), 2 * usize::from(shaft.streamed()), "one stream for each voice");
        desk.run(121);
        let mixer = desk.output.mixer();
        assert!(!mixer.is_playing(old) && mixer.is_playing(new) && mixer.active() == 1, "two seconds on, the old piece has ended");
        assert_eq!(desk.audio.streams(), usize::from(shaft.streamed()), "and its stream with it");
        assert_eq!(mixer.underruns(), 0);
    };
    let ([shaft, shaft_streamed], [sides, sides_streamed]) = (both(SHAFT), both(SIDES));
    let (mut decoded, mut streamed) = (Desk::new(RATE), Desk::new(RATE));
    script(&mut decoded, &shaft, &sides);
    script(&mut streamed, &shaft_streamed, &sides_streamed);
    assert_same(&streamed.heard, &decoded.heard, "a cross-fade");
    write_audio_proof("two-streams-crossfade", &streamed.heard);
}

#[derive(Clone)]
struct Empty;

impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn a_sound_with_a_place_can_be_streamed() {
    let script = |sound: &Sound| {
        let mut cfg = Config::new("test");
        cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
        let (audio, mut output) = Audio::offline(RATE);
        let mut game = HeadlessGame::with_audio(&cfg, 1, audio, |_| Empty).unwrap();
        game.engine.audio.set_listener(Vec2::new(10.0, 10.0));
        let voice = game.engine.audio.play_at(Play::new(sound).looped(true), Vec2::new(60.0, 10.0));
        let mut heard = vec![9.0; 30 * TICK * 2];
        for tick in heard.chunks_mut(TICK * 2) {
            game.step();
            output.render(tick);
        }
        assert!(output.mixer().is_playing(voice));
        assert_eq!(game.engine.audio.streams(), usize::from(sound.streamed()));
        heard
    };
    let [decoded, streamed] = both(SIDES);
    let (want, got) = (script(&decoded), script(&streamed));
    assert!(want.iter().any(|&s| s != 0.0));
    assert_same(&got, &want, "a placed sound");
}

#[test]
fn a_stream_is_forgotten_when_its_voice_ends() {
    let [_, chord] = both(CHORD);
    let mut desk = Desk::new(RATE);

    desk.audio.play(&chord);
    assert_eq!(desk.audio.streams(), 1, "a play has its stream at once");
    desk.run(30);
    assert_eq!((desk.output.mixer().active(), desk.audio.streams()), (0, 0));

    let voice = desk.audio.play(Play::new(&chord).looped(true));
    desk.run(10);
    desk.audio.stop(voice);
    desk.run(2);
    assert_eq!((desk.output.mixer().active(), desk.audio.streams()), (0, 0));

    for _ in 0..70 {
        desk.audio.play(Play::new(&chord).looped(true));
    }
    assert_eq!(desk.audio.streams(), 70);
    desk.run(2);
    assert_eq!((desk.output.mixer().active(), desk.audio.streams()), (64, 64));
    assert_eq!(desk.output.mixer().underruns(), 0);

    let Desk { mut audio, output, .. } = desk;
    drop(output);
    audio.update();
    assert_eq!(audio.streams(), 0);

    let mut silent = Audio::silent();
    silent.play_music(&chord, 1.0);
    silent.update();
    assert_eq!(silent.streams(), 0);
}

#[test]
fn a_bare_mixer_plays_a_stream_through_a_feeder() {
    let [decoded, streamed] = both(SIDES);
    let render = |mixer: &mut Mixer, feeder: &mut Feeder| {
        let mut heard = vec![9.0; 40 * TICK * 2];
        for tick in heard.chunks_mut(TICK * 2) {
            feeder.fill();
            mixer.render(tick);
        }
        heard
    };
    let play = |sound: &Sound| Play::new(sound).loop_between(1_000, 8_000).pitch(1.2);

    let (mut mixer, mut feeder) = (Mixer::new(RATE), Feeder::new());
    mixer.play(play(&decoded));
    let want = render(&mut mixer, &mut feeder);

    let (mut mixer, mut feeder) = (Mixer::new(RATE), Feeder::new());
    let id = VoiceId(7);
    let cmd = feeder.play(id, play(&streamed));
    assert!(matches!(&cmd, Command::Play { play, .. } if play.is_streamed()));
    mixer.apply(cmd);
    assert!(mixer.is_playing(id) && feeder.streams() == 1);
    let got = render(&mut mixer, &mut feeder);
    assert_same(&got, &want, "a mixer and a feeder");

    assert!(Command::play(id, play(&streamed)).is_err(), "streamed play requires a Feeder");
    assert!(matches!(Command::play(id, play(&decoded)), Ok(Command::Play { play, .. }) if !play.is_streamed()));
    assert!(matches!(feeder.play(id, play(&decoded)), Command::Play { play, .. } if !play.is_streamed()));
    assert_eq!(feeder.streams(), 1);

    let (mut mixer, mut feeder) = (Mixer::new(RATE), Feeder::new());
    mixer.apply(feeder.play(id, Play::new(&streamed).looped(true)));
    drop(feeder);
    let mut out = vec![9.0; RATE as usize / 2 * 2];
    mixer.render(&mut out);
    assert_eq!(mixer.active(), 0);
    assert!(out[11_000 * 2..11_002 * 2].iter().any(|&s| s != 0.0) && out[12_100 * 2..].iter().all(|&s| s == 0.0));

    let mut mixer = Mixer::new(RATE);
    let kept = mixer.play(Play::new(&decoded).looped(true));
    let refused = mixer.play(Play::new(&streamed));
    assert!(mixer.is_playing(kept) && !mixer.is_playing(refused) && mixer.active() == 1);
    assert!(mixer.take_retired().next().is_some_and(|sound| sound.streamed()));
}

/// What streaming costs (SPEC.md section 19.5). Run it in a release build:
/// `cargo test --release --test audio_stream -- --ignored --nocapture cost`. Each time is
/// the median of five batches after a warm-up batch, and beside it the quietest stretch
/// of any batch, which is the number to read on a machine that is doing other work.
/// With `VOIDLITH_LONG_OGG` set to an Ogg file it also prints what loading that file
/// costs, streamed and decoded whole.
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

    fn block(sound: &Sound, voices: usize) -> (f64, f64) {
        let (mut mixer, mut feeder) = (Mixer::new(RATE), Feeder::new());
        for id in 0..voices {
            let play = Play::new(sound).looped(true).pitch(1.0 + id as f32 * 0.01).pan(id as f32 / 32.0 - 1.0);
            mixer.apply(feeder.play(VoiceId(id as u64 + 1), play));
        }
        let mut out = vec![0.0; 512 * 2];
        let cost = measure(|| {
            feeder.fill();
            let start = Instant::now();
            for _ in 0..32 {
                mixer.render(&mut out);
            }
            start.elapsed().as_secs_f64() * 1e6 / 32.0
        });
        assert_eq!((mixer.active(), mixer.underruns()), (voices, 0));
        cost
    }

    let noise = {
        let mut seed = 0x2545_f491u32;
        let samples = (0..RATE * 2).map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 8) as f32 / 8_388_608.0 - 1.0
        });
        Sound::from_samples(RATE, 2, samples.collect()).unwrap()
    };
    let [decoded, streamed] = both(SHAFT);
    let say = |what: &str, (median, least): (f64, f64), unit: &str| println!("cost: {what}: {median:.2} {unit} (quietest stretch {least:.2} {unit})");
    say("64 decoded voices, a block of 512 frames", block(&noise, 64), "us");
    say("1 decoded voice, a block of 512 frames", block(&decoded, 1), "us");
    say("1 streamed voice, a block of 512 frames", block(&streamed, 1), "us");

    let (mut mixer, mut feeder) = (Mixer::new(RATE), Feeder::new());
    mixer.apply(feeder.play(VoiceId(1), Play::new(&streamed).looped(true)));
    let mut out = vec![0.0; TICK * 2];
    let per_second = measure(|| {
        let mut spent = std::time::Duration::ZERO;
        for _ in 0..60 {
            mixer.render(&mut out);
            let start = Instant::now();
            feeder.fill();
            spent += start.elapsed();
        }
        spent.as_secs_f64() * 1e3
    });
    assert_eq!(mixer.underruns(), 0);
    say("the feeder, for a second of stereo sound at 44,100 Hz", per_second, "ms");

    let mut desk = Desk::new(RATE);
    let play = measure(|| {
        let start = Instant::now();
        let voice = desk.audio.play(Play::new(&streamed));
        let spent = start.elapsed().as_secs_f64() * 1e3;
        desk.audio.stop(voice);
        desk.heard.clear();
        desk.run(2);
        spent
    });
    assert_eq!(desk.audio.streams(), 0);
    say("a play of a streamed sound, on the thread that plays it", play, "ms");

    if let Ok(path) = std::env::var("VOIDLITH_LONG_OGG") {
        fn resident_bytes() -> usize {
            let statm = std::fs::read_to_string("/proc/self/statm").unwrap();
            statm.split_whitespace().nth(1).unwrap().parse::<usize>().unwrap() * 4096
        }
        let file = std::fs::metadata(&path).unwrap().len();
        let mut desk = Desk::new(RATE);
        let before = resident_bytes();
        let start = Instant::now();
        let sound = Sound::load_stream(&path).unwrap();
        let loaded = start.elapsed().as_secs_f64() * 1e3;
        desk.audio.play_music(&sound, 0.0);
        for _ in 0..(sound.seconds() * 30.0) as usize {
            desk.audio.update();
            desk.heard.clear();
            desk.render(TICK);
        }
        let streaming = resident_bytes();
        println!("cost: {path} is {file} bytes and {:.1} seconds", sound.seconds());
        println!("cost: streamed, it loads in {loaded:.2} ms and holds {} bytes; half way through, resident memory is up by {} bytes", sound.memory(), streaming.saturating_sub(before));
        let start = Instant::now();
        let whole = Sound::load(&path).unwrap();
        let loaded = start.elapsed().as_secs_f64() * 1e3;
        println!("cost: decoded whole, it loads in {loaded:.2} ms and holds {} bytes; resident memory is up by {} bytes more", whole.memory(), resident_bytes().saturating_sub(streaming));
    }
}
