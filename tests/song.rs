//! Tracker songs read from `tune 1` text and rendered offline (SPEC.md section 16.2). Each
//! test works out what it expects from the definitions there.

use voidlith::audio::{Audio, Command, Mixer, Play, Song, Sound, VoiceId};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use std::collections::BTreeMap;

const RATE: u32 = 48_000;
/// Output frames a tick at 60 ticks a second.
const TICK: usize = 800;
const CAVES: &str = include_str!("../examples/assets/tunes/caves.tune");

fn song(text: &str) -> Song {
    Song::parse(text, &Audio::silent()).unwrap()
}

/// Renders `frames` frames and returns the left side, which the right side must equal.
fn render(mixer: &mut Mixer, frames: usize) -> Vec<f32> {
    let mut out = vec![9.0; frames * 2];
    mixer.render(&mut out);
    let (left, right): (Vec<f32>, Vec<f32>) = out.chunks_exact(2).map(|frame| (frame[0], frame[1])).unzip();
    assert_eq!(left, right);
    left
}

/// A mixer playing `song` from its start.
fn playing(song: &Song) -> (Mixer, VoiceId) {
    let mut mixer = Mixer::new(RATE);
    let id = mixer.play(Play::new(song.sound()));
    (mixer, id)
}

#[test]
fn a_song_renders_the_same_samples_twice() {
    let caves = song(CAVES);
    assert_eq!((caves.rate(), caves.tick_rate(), caves.speed()), (RATE, 60, 7));
    let seconds = 40 * RATE as usize;
    let once = render(&mut playing(&caves).0, seconds);
    let again = render(&mut playing(&song(CAVES)).0, seconds);
    assert_eq!(once, again);
    assert!(once.iter().filter(|s| s.abs() > 0.01).count() > seconds / 2, "the song is heard");
    let (mut mixer, _) = playing(&caves);
    let mut pieces = Vec::new();
    for len in [1, 333, 2_048, 7, 4_801, 799].iter().cycle() {
        if pieces.len() >= seconds {
            break;
        }
        pieces.extend(render(&mut mixer, (*len).min(seconds - pieces.len())));
    }
    assert_eq!(pieces, once);
}

#[test]
fn rows_begin_on_tick_boundaries() {
    let mut text = String::from("tune 1\nspeed 6\nvoice lead pulse volume 1\npattern a\n");
    let notes = ["C-4", "E-4", "G-4", "C-5", "D#3", "A-2", "F#6", "B-4"];
    for note in notes {
        text += &format!("{note}\n===\n");
    }
    text += "order a\n";
    let rows = song(&text);
    assert_eq!(rows.rows(), 16);
    let out = render(&mut playing(&rows).0, 16 * 6 * TICK + 10);
    for row in 0..16 {
        let first = row * 6 * TICK;
        assert_eq!(rows.row_frame(row), first as u64);
        if row % 2 == 0 {
            assert_eq!(out[first], 1.0, "row {row} begins on frame {first}");
            if row > 0 {
                assert_eq!(out[first - 1], 0.0, "the cut row before row {row} is silent to its end");
            }
        } else {
            assert_ne!(out[first - 1], 0.0, "the note before row {row} sounds to its last frame");
            assert!(out[first..first + 6 * TICK].iter().all(|s| *s == 0.0), "row {row} cuts the note on its first frame");
        }
    }
    let odd = rows.at(RATE, 144).unwrap();
    for row in 0..16u64 {
        assert_eq!(odd.row_frame(row as usize), row * 6 * RATE as u64 / 144);
    }
    let out = render(&mut playing(&odd).0, odd.frames() as usize);
    for row in (0..16).step_by(2) {
        let first = odd.row_frame(row) as usize;
        assert_eq!((out[first], if row > 0 { out[first - 1] } else { 0.0 }), (1.0, 0.0), "row {row}");
    }
}

/// A game that starts a song on a tick of its own, and rewinds when asked.
#[derive(Clone)]
struct Player {
    song: Song,
    starts_on: u64,
    /// Rewind this many ticks in the update that plays tick `.0` (`Time::played`), which a
    /// rewind does not turn back, so the restored game does not ask again.
    rewind: Option<(u64, u64)>,
    /// Slow motion from the first tick.
    scale: f32,
    /// The tick a hit-stop of four ticks begins on.
    hitstop_on: Option<u64>,
    /// The ticks the game pauses the song on and lets it go on.
    paused_on: Option<(u64, u64)>,
    id: Option<VoiceId>,
}

impl Player {
    fn init(ctx: &mut Ctx, starts_on: u64) -> Player {
        Player { song: Song::parse(CAVES, ctx.audio).unwrap(), starts_on, rewind: None, scale: 1.0, hitstop_on: None, paused_on: None, id: None }
    }
}

impl Game for Player {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        if tick == self.starts_on {
            self.id = Some(ctx.audio.play_song(&self.song));
        }
        if self.hitstop_on == Some(tick) {
            ctx.time.hitstop(4);
        }
        if let (Some((pause, resume)), Some(id)) = (self.paused_on, self.id) {
            if tick == pause {
                ctx.audio.pause(id);
            } else if tick == resume {
                ctx.audio.resume(id);
            }
        }
        if tick == 0 {
            ctx.time.set_scale(self.scale);
        }
        if let Some((played, ticks)) = self.rewind
            && ctx.time.played() == played
        {
            ctx.time.rewind(ticks);
        }
    }

    fn draw(&self, _: &mut Frame) {}
}

/// A game with no GPU that starts caves on `starts_on`, with its sound rendered offline.
fn player(starts_on: u64) -> (HeadlessGame<Player>, voidlith::audio::AudioOutput) {
    let mut h = HeadlessGame::without_gpu(&Config::new("song"), 1, move |ctx| Player::init(ctx, starts_on)).unwrap();
    let output = h.engine.audio.connect_offline(RATE);
    (h, output)
}

/// One tick, and the sound that follows it: the render a device would play next.
fn tick(h: &mut HeadlessGame<Player>, output: &mut voidlith::audio::AudioOutput) -> Vec<f32> {
    h.step();
    let mut out = vec![0.0; TICK * 2];
    output.render(&mut out);
    out.chunks_exact(2).map(|frame| frame[0]).collect()
}

/// The frames a song takes to fade into a place it is moved to, or a gain to change: 5 ms.
const FADE: usize = 240;

/// A song moved while heard: from `was`, where it was, to `to`, where it was moved, over
/// `FADE` frames.
fn crossed(was: &[f32], to: &[f32]) -> Vec<f32> {
    to.iter()
        .enumerate()
        .map(|(i, &to)| match was.get(i).filter(|_| i < FADE) {
            Some(&was) => was + (to - was) * ((i + 1) as f32 / FADE as f32),
            None => to,
        })
        .collect()
}

/// `first` as heard while the gain rises over the 5 ms any change takes, from silence.
fn ramped(first: &[f32]) -> Vec<f32> {
    let ramp = 1.0 / (RATE as f32 * 0.005);
    let mut gain = 0.0f32;
    first
        .iter()
        .map(|s| {
            gain += (1.0 - gain).clamp(-ramp, ramp);
            s * gain
        })
        .collect()
}

#[test]
fn a_rewind_and_replay_play_the_same_samples() {
    let (mut h, mut output) = player(0);
    h.engine.keep_rewind(600);
    let mut first = vec![Vec::new()];
    for _ in 0..240 {
        first.push(tick(&mut h, &mut output));
    }
    assert_eq!(h.engine.time.tick, 240);
    h.engine.game.rewind = Some((h.engine.time.played(), 121));
    let landed = tick(&mut h, &mut output);
    assert_eq!(h.engine.time.tick, 120);
    assert!(first[120].iter().any(|s| s.abs() > 0.01));
    assert_eq!(landed[FADE..], first[120][FADE..]);
    for at in 121..=240 {
        assert_eq!(tick(&mut h, &mut output), first[at], "tick {at}");
    }

    let (mut h, mut output) = player(30);
    h.engine.enable_time_controls(400);
    h.engine.record_input(400);
    let live: Vec<Vec<f32>> = (0..300).map(|_| tick(&mut h, &mut output)).collect();
    assert!(live[..30].iter().flatten().all(|s| *s == 0.0));
    assert!(live[30].iter().any(|s| s.abs() > 0.01), "the song starts after tick 30");
    h.engine.scrub_to(0).unwrap();
    h.engine.replay_recorded().unwrap();
    let replayed: Vec<Vec<f32>> = (0..300).map(|_| tick(&mut h, &mut output)).collect();
    assert_eq!(replayed[30..299], live[30..299]);
    assert!(!h.engine.replaying());
    assert!(replayed[299][FADE..].iter().all(|s| *s == 0.0));
}

#[test]
fn a_rewind_across_a_hit_stop_and_a_pause_lands_where_the_song_was() {
    let (mut h, mut output) = player(0);
    h.engine.game.hitstop_on = Some(60);
    h.engine.game.paused_on = Some((100, 130));
    h.engine.keep_rewind(600);
    let mut first: BTreeMap<u64, Vec<Vec<f32>>> = BTreeMap::new();
    for _ in 0..240 {
        let out = tick(&mut h, &mut output);
        first.entry(h.engine.time.tick).or_default().push(out);
    }
    assert_eq!((h.engine.time.tick, first[&61].len()), (236, 5));
    assert!(first[&110][0].iter().all(|s| *s == 0.0), "paused");
    for to in [200, 115, 80, 50] {
        let now = h.engine.time.tick;
        h.engine.game.rewind = Some((h.engine.time.played(), now - to + 1));
        let landed = tick(&mut h, &mut output);
        assert_eq!(h.engine.time.tick, to);
        assert_eq!(landed[FADE..], first[&to][0][FADE..], "landed on {to}");
        let mut again: BTreeMap<u64, Vec<Vec<f32>>> = BTreeMap::new();
        while h.engine.time.tick < 236 || again.get(&236).is_none() {
            let out = tick(&mut h, &mut output);
            again.entry(h.engine.time.tick).or_default().push(out);
        }
        for (at, renders) in again {
            assert_eq!(renders, first[&at], "tick {at}, after landing on {to}");
        }
    }
}

#[test]
fn a_rewind_by_one_tick_in_slow_motion_or_after_a_pause_lands_where_the_song_was() {
    let straight = |scale: f32| {
        let (mut h, mut output) = player(0);
        h.engine.game.scale = scale;
        let mut first: BTreeMap<u64, Vec<f32>> = BTreeMap::new();
        for _ in 0..300 {
            let out = tick(&mut h, &mut output);
            first.entry(h.engine.time.tick).or_insert(out);
        }
        first
    };
    let first = straight(1.0);
    let (mut h, mut output) = player(0);
    h.engine.keep_rewind(600);
    for _ in 0..120 {
        tick(&mut h, &mut output);
    }
    h.engine.game.rewind = Some((h.engine.time.played(), 1));
    let landed = tick(&mut h, &mut output);
    assert_eq!(h.engine.time.tick, 120);
    assert_eq!(landed[FADE..], first[&120][FADE..]);
    for at in 121..150 {
        assert_eq!(tick(&mut h, &mut output), first[&at], "tick {at}");
    }

    let slow = straight(0.5);
    let (mut h, mut output) = player(0);
    h.engine.game.scale = 0.5;
    h.engine.keep_rewind(600);
    while h.engine.time.tick < 120 {
        tick(&mut h, &mut output);
    }
    h.engine.game.rewind = Some((h.engine.time.played(), 61));
    let landed = loop {
        let out = tick(&mut h, &mut output);
        if h.engine.time.tick != 120 {
            break out;
        }
    };
    assert_eq!(h.engine.time.tick, 60);
    assert_eq!(landed[FADE..], slow[&60][FADE..]);

    let (mut h, mut output) = player(0);
    h.engine.enable_time_controls(600);
    h.engine.keep_rewind(600);
    let mut heard: BTreeMap<u64, Vec<f32>> = BTreeMap::new();
    for _ in 0..100 {
        let out = tick(&mut h, &mut output);
        heard.insert(h.engine.time.tick, out);
    }
    h.engine.pause();
    let mut held = vec![0.0; TICK * 2];
    for _ in 0..30 {
        output.render(&mut held);
    }
    assert!(held.iter().all(|s| *s == 0.0), "held while the game is");
    h.engine.resume();
    for _ in 0..100 {
        let out = tick(&mut h, &mut output);
        heard.insert(h.engine.time.tick, out);
    }
    assert_eq!(heard[&150][FADE..], first[&150][FADE..], "on its tick after the pause");
    h.engine.game.rewind = Some((h.engine.time.played(), 51));
    let landed = tick(&mut h, &mut output);
    assert_eq!(h.engine.time.tick, 150);
    assert_eq!(landed[FADE..], heard[&150][FADE..]);
}

#[test]
fn the_order_loops_back_to_its_loop_index() {
    let text = "tune 1\nspeed 3\nvoice lead triangle volume 1\n\
                pattern a\nC-4\nD-4\n...\n\
                pattern b\nE-4 v12\n...\nG-4\n---\n\
                pattern c\nA-4 a47\nB-4\n\
                order a b c\nloop 1\n";
    let looped = song(text);
    let frame = |row: usize| looped.row_frame(row) as usize;
    let (b, end) = (frame(3), frame(9));
    assert_eq!((looped.loop_frame(), looped.frames()), (Some(b as u64), end as u64));
    let rounds = end + 2 * (end - b);
    let (mut mixer, id) = playing(&looped);
    let out = render(&mut mixer, rounds);
    for round in 1..3 {
        let at = end + (round - 1) * (end - b);
        assert_eq!(out[at..at + (end - b)], out[b..end], "round {round} goes back to b and plays b and c again");
    }
    assert!(out[..b].iter().any(|s| *s != 0.0));
    assert_eq!(mixer.position(id), Some(b as f64 + ((rounds - end) % (end - b)) as f64));
}

/// A recording that rises from 0 by one part in `RAMP` a frame: played at a pitch, how
/// fast it rises says the pitch.
const RAMP: usize = 480_000;

fn ramp() -> Sound {
    Sound::from_samples(RATE, 1, (0..RAMP).map(|i| i as f32 / RAMP as f32).collect()).unwrap()
}

#[test]
fn each_effect_moves_the_pitch_or_volume_it_names() {
    let mut audio = Audio::silent();
    audio.add("ramp", ramp());
    let text = "tune 1\nspeed 6\nvoice saw sample ramp volume 1\npattern p\n\
                C-4 a47\nC-4 u50\n...\nC-4 d25\nC-4 b46\n... b46\nC-4 v15\nC-4 v10\nC-4 v5\nC-4 v0\norder p\n";
    let effects = Song::parse(text, &audio).unwrap();
    let out = render(&mut playing(&effects).0, effects.frames() as usize);
    let c4 = 440.0 * 2f64.powf(-9.0 / 12.0);
    let heard = |t: usize, volume: f64| {
        let (a, b) = (out[t * TICK + 1] as f64, out[t * TICK + TICK - 1] as f64);
        (b - a) / (TICK - 2) as f64 * RAMP as f64 / volume * c4
    };
    let hertz = |semitones: f64| c4 * (semitones / 12.0).exp2();
    let sine = |ticks: f64| 6.0 / 16.0 * (std::f64::consts::TAU * 4.0 * ticks / 64.0).sin();
    let mut want = Vec::new();
    want.extend((0..6).map(|k| hertz([0.0, 4.0, 7.0][k % 3])));
    want.extend((0..6).map(|k| hertz(k as f64 * 0.5)));
    want.extend((0..6).map(|_| hertz(3.0)));
    want.extend((0..6).map(|k| hertz(-0.25 * k as f64)));
    want.extend((0..12).map(|k| hertz(sine(k as f64))));
    for (t, want) in want.iter().enumerate() {
        let got = heard(t, 1.0);
        assert!((got - want).abs() < 1.0, "tick {t}: {got} hertz against {want}");
    }
    for (row, volume) in [(6, 15.0), (7, 10.0), (8, 5.0), (9, 0.0)] {
        let first = row * 6 * TICK;
        let step = out[first + 1] - out[first];
        assert!((step as f64 - volume / 15.0 / RAMP as f64).abs() < 1e-9, "row {row}: {step}");
        let got = heard(row * 6, 1.0);
        assert!((got - c4 * volume / 15.0).abs() < 1.0, "row {row} at volume {volume}: {got}");
    }
    let long = format!("tune 1\nspeed 255\nvoice lead pulse\npattern p\nC-4 d9999\n{}order p\n", "... d9999\n".repeat(900));
    assert_eq!(song(&long).rows(), 901);
}

#[test]
fn a_bad_tune_names_its_line_and_column() {
    let mut audio = Audio::silent();
    audio.add("ramp", ramp());
    let head = "tune 1\nspeed 6\nvoice lead pulse\nvoice bass triangle\n";
    let cases = [
        (format!("{head}pattern a\nC-4 | H-4\norder a\n"), "line 6, column 7: expected a note such as C-4"),
        (format!("{head}pattern a\nC-4 | ...\n... \norder a\n"), "line 7, column 4: expected 2 cells, one for each voice, separated by |, found 1"),
        (format!("tune 1\nspeed 6\nvoice lead square\npattern a\nC-4\norder a\n"), "line 3, column 12: expected a wave: pulse, triangle, noise, noise-short or sample, found \"square\""),
        (format!("{head}pattern a\nC-4 | ...\norder a b\n"), "line 7, column 9: expected the name of a pattern, found \"b\", which no pattern has"),
        (format!("tune 1\nspeed 6\nvoice drum sample kick\npattern a\nC-4\norder a\n"), "line 3, column 19: expected the name of a sound added to the audio, found \"kick\", which is not loaded"),
        (format!("tune 2\n"), "line 1, column 6: expected version 1 of the tune format"),
        (format!("{head}pattern a\nC-4 x9 | ...\norder a\n"), "line 6, column 5: expected an effect"),
    ];
    for (text, want) in cases {
        let error = Song::parse(&text, &audio).unwrap_err();
        assert!(error.starts_with(want), "{error:?} should start {want:?}");
    }
    assert!(Song::parse(&format!("{head}pattern a\nC-4 | ...\norder a\n"), &audio).is_ok());
}

#[test]
fn a_seek_moves_a_song_to_its_frame_and_a_pause_holds_it() {
    let caves = song(CAVES);
    let whole = render(&mut playing(&caves).0, 30 * RATE as usize);
    let (mut mixer, id) = playing(&caves);
    render(&mut mixer, 1_000);
    let mut was = 1_000;
    for frame in [500_000usize, 3_000, 1_200_000] {
        mixer.apply(Command::Seek { id, frame: frame as u64 });
        let got = render(&mut mixer, 4_000);
        assert_eq!(got, crossed(&whole[was..was + FADE], &whole[frame..frame + 4_000]), "seek to {frame}");
        was = frame + 4_000;
    }
    mixer.apply(Command::Pause { id, on: true });
    render(&mut mixer, 1_000);
    let held = mixer.position(id).unwrap();
    render(&mut mixer, 48_000);
    assert_eq!(mixer.position(id), Some(held));
    mixer.apply(Command::Pause { id, on: false });
    let at = held as usize;
    assert_eq!(render(&mut mixer, 4_000), ramped(&whole[at..at + 4_000]));
    let looped = (caves.frames() + 1_000) as usize;
    mixer.apply(Command::Seek { id, frame: looped as u64 });
    render(&mut mixer, 1);
    assert_eq!(mixer.position(id), Some((caves.loop_frame().unwrap() + 1_001) as f64));
    let mut other = Mixer::new(44_100);
    let id = other.play(Play::new(caves.sound()));
    render(&mut other, 1);
    assert_eq!(other.position(id), None);
}

/// Mixer time for a block of 512 frames: 64 chip voices, and one four-voice song; the time
/// of a seek, of reading caves.tune, and of `keep_time` with no song.
#[test]
#[ignore]
fn cost() {
    use voidlith::audio::{Envelope, MAX_VOICES, Tone};
    use std::time::Instant;
    fn median(mut runs: Vec<f64>) -> f64 {
        runs.sort_by(f64::total_cmp);
        runs[runs.len() / 2]
    }
    fn timed(batches: usize, per: usize, mut work: impl FnMut()) -> f64 {
        for _ in 0..per {
            work();
        }
        median(
            (0..batches)
                .map(|_| {
                    let start = Instant::now();
                    for _ in 0..per {
                        work();
                    }
                    start.elapsed().as_secs_f64() * 1e6 / per as f64
                })
                .collect(),
        )
    }
    let mut out = vec![0.0f32; 1024];

    let mut chips = Mixer::new(RATE);
    let envelope = Envelope { attack: 0.01, decay: 0.1, sustain: 0.6, release: 0.2 };
    for n in 0..MAX_VOICES {
        let tone = [Tone::pulse(0.25), Tone::triangle(), Tone::noise(9_000.0), Tone::short_noise(2_000.0)][n % 4];
        chips.play(Play::new(&Sound::tone(tone)).looped(true).note(40.0 + n as f32).volume(0.01).envelope(envelope));
    }
    let chip_block = timed(5, 2_000, || chips.render(&mut out));

    let caves = song(CAVES);
    let (mut mixer, id) = playing(&caves);
    let song_block = timed(5, 2_000, || mixer.render(&mut out));
    let mut frame = 0u64;
    let seek = timed(5, 20_000, || {
        frame = (frame + 77_777) % caves.frames();
        mixer.apply(Command::Seek { id, frame });
    });
    let read = timed(5, 50, || drop(song(CAVES)));
    let mut audio = Audio::silent();
    let mut time = voidlith::prelude::Time::new(60);
    let keep = timed(5, 1_000_000, || {
        time.tick += 1;
        audio.keep_time(&time);
    });
    println!("64 chip voices, a block of 512: {chip_block:.2} us");
    println!("caves, four voices, a block of 512: {song_block:.2} us");
    println!("a seek: {seek:.3} us");
    println!("reading caves.tune: {read:.1} us");
    println!("keep_time with no song: {:.1} ns", keep * 1_000.0);
}
