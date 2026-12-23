//! Pausing sound (SPEC.md section 16.2): one voice, one bus or the whole
//! mixer, rendered offline. A paused sound fades out over the mixer's ramp, holds its place
//! while silent, and fades back in from that same sample; no step at either edge is larger
//! than the ramp allows.

use voidlith::audio::{Audio, AudioOutput, Bus, Play, Sound};
#[cfg(feature = "lua")]
use voidlith::headless::HeadlessGame;
#[cfg(feature = "lua")]
use voidlith::prelude::*;

const RATE: u32 = 48_000;
/// The mixer's ramp: a gain moves at most this much from one frame to the next (5 ms).
const RAMP: f32 = 1.0 / (RATE as f32 * 0.005);
/// Frames the ramp takes from full gain to nothing.
const RAMP_FRAMES: usize = 240;

/// A slow rise from 0.25 to 0.75 over a second: each sample says where in the sound it is.
fn rising() -> Sound {
    Sound::from_samples(RATE, 1, (0..RATE).map(|i| 0.25 + 0.5 * i as f32 / RATE as f32).collect()).unwrap()
}

/// A steady 0.2.
fn steady(frames: usize) -> Sound {
    Sound::from_samples(RATE, 1, vec![0.2; frames]).unwrap()
}

/// Renders `frames` frames and returns the left side; both sides are alike here.
fn render(out: &mut AudioOutput, frames: usize) -> Vec<f32> {
    let mut buf = vec![9.0; frames * 2];
    out.render(&mut buf);
    buf.iter().step_by(2).copied().collect()
}

/// The largest change from one sample to the next.
fn largest_step(samples: &[f32]) -> f32 {
    samples.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

#[test]
fn a_paused_bus_is_silent_and_resumes_at_the_same_sample() {
    let (mut audio, mut out) = Audio::offline(RATE);
    let music = audio.play_music(&rising(), 0.0);
    audio.play(Play::new(&steady(RATE as usize * 4)).looped(true));
    let mut heard = render(&mut out, 4800);
    let at_pause = out.mixer().position(music).unwrap();
    assert_eq!(at_pause, 4800.0);

    // Pause the music: it fades out over the ramp, and then only the effects are heard.
    audio.pause_bus(Bus::Music);
    assert!(audio.bus_paused(Bus::Music) && !audio.bus_paused(Bus::Effects));
    let paused = render(&mut out, 4800);
    assert!(paused[RAMP_FRAMES..].iter().all(|&s| s == 0.2), "the music bus is silent once faded");
    let held = out.mixer().position(music).unwrap();
    assert!(held - at_pause <= RAMP_FRAMES as f64 + 1.0, "it played only while it faded, the ramp and its last step: {} frames", held - at_pause);
    assert!(out.mixer().is_playing(music) && out.mixer().is_paused(music));
    heard.extend(&paused);

    // Paused for a whole second more, it stays where it was.
    heard.extend(render(&mut out, RATE as usize));
    assert_eq!(out.mixer().position(music).unwrap(), held, "a paused voice holds its place");

    // Resumed: it goes on from that sample, fading in over the ramp.
    audio.resume_bus(Bus::Music);
    let resumed = render(&mut out, 4800);
    assert_eq!(out.mixer().position(music).unwrap(), held + 4800.0, "and goes on from there");
    // After the ramp, the music is the sample it held on, plus what came since: the rise
    // goes on from where it stopped.
    let want = 0.2 + 0.25 + 0.5 * (held as f32 + RAMP_FRAMES as f32) / RATE as f32;
    assert!((resumed[RAMP_FRAMES] - want).abs() < 1e-4, "{} against {want}", resumed[RAMP_FRAMES]);
    heard.extend(&resumed);

    // No step anywhere is larger than the ramp lets the loudest sample move, plus the rise's own.
    let allowed = 0.75 * RAMP + 0.5 / RATE as f32 + 1e-5;
    assert!(largest_step(&heard) <= allowed, "a step of {} where the ramp allows {allowed}", largest_step(&heard));
}

#[test]
fn one_voice_pauses_alone_and_everything_pauses_together() {
    let (mut audio, mut out) = Audio::offline(RATE);
    let a = audio.play(Play::new(&steady(RATE as usize * 4)).looped(true));
    let b = audio.play(Play::new(&steady(RATE as usize * 4)).looped(true));
    render(&mut out, 1000);
    audio.pause(a);
    let heard = render(&mut out, 1000);
    assert!(heard[RAMP_FRAMES..].iter().all(|&s| (s - 0.2).abs() < 1e-6), "the other voice plays on");
    assert!(out.mixer().is_paused(a) && !out.mixer().is_paused(b));
    let held = out.mixer().position(a).unwrap();

    audio.pause_all();
    let silent = render(&mut out, 1000);
    assert!(silent[RAMP_FRAMES..].iter().all(|&s| s == 0.0), "pause_all silences everything");
    assert!(largest_step(&silent) <= 0.2 * RAMP + 1e-6);
    let b_held = out.mixer().position(b).unwrap();
    render(&mut out, 1000);
    assert_eq!(out.mixer().position(b), Some(b_held));

    // Resuming everything leaves the voice paused on its own as it was.
    audio.resume_all();
    let back = render(&mut out, 1000);
    assert!(back[RAMP_FRAMES..].iter().all(|&s| (s - 0.2).abs() < 1e-6));
    assert_eq!(out.mixer().position(a), Some(held));
    audio.resume(a);
    let both = render(&mut out, 1000);
    assert!((both[999] - 0.4).abs() < 1e-6 && largest_step(&both) <= 0.2 * RAMP + 1e-6);
}

#[test]
fn a_sound_started_on_a_paused_bus_waits() {
    let (mut audio, mut out) = Audio::offline(RATE);
    audio.pause_bus(Bus::Effects);
    let shot = audio.play(&steady(2000));
    let waiting = render(&mut out, 3000);
    assert!(waiting.iter().all(|&s| s == 0.0), "it does not sound");
    assert_eq!(out.mixer().position(shot), Some(0.0), "nor move: it has not begun");
    audio.resume_bus(Bus::Effects);
    let played = render(&mut out, 3000);
    // It begins from its start, fading in over the ramp, and ends where a sound of 2000
    // frames does.
    assert!(played[0] <= 0.2 * RAMP + 1e-6 && (played[RAMP_FRAMES] - 0.2).abs() < 1e-6);
    assert!(played[1999] > 0.0 && played[2000] == 0.0);
    assert!(!out.mixer().is_playing(shot));
}

#[test]
fn a_paused_sound_that_is_stopped_ends() {
    let (mut audio, mut out) = Audio::offline(RATE);
    let id = audio.play(Play::new(&steady(RATE as usize)).looped(true));
    audio.pause(id);
    render(&mut out, 1000);
    assert!(out.mixer().is_playing(id));
    audio.stop(id);
    render(&mut out, 10);
    assert!(!out.mixer().is_playing(id) && out.mixer().active() == 0);
}

#[cfg(feature = "lua")]
#[derive(Clone)]
struct Empty;

#[cfg(feature = "lua")]
impl Empty {
    fn init(_: &mut Ctx) -> Self {
        Empty
    }
}

#[cfg(feature = "lua")]
impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[cfg(feature = "lua")]
#[test]
fn scripts_pause_and_resume_a_sound_and_a_bus() {
    let mut cfg = Config::new("pause");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.hot_reload.enabled = false;
    let mut out = h.engine.audio.connect_offline(RATE);
    h.engine.audio.add("tone", steady(RATE as usize * 4));
    // Tick 0: play two tones, one on the music bus. Tick 1: pause the effects voice. Tick 3:
    // pause the music bus and resume the voice. Tick 5: resume the music.
    let src = "return { update = function(self)
        local t = time.tick()
        if t == 0 then
            self.vars.voice = audio.play('tone', { loop = true })
            audio.play('tone', { loop = true, bus = 'music' })
        elseif t == 1 then
            audio.pause(self.vars.voice)
        elseif t == 3 then
            audio.pause('music')
            audio.resume(self.vars.voice)
        elseif t == 5 then
            audio.resume('music')
        end
    end }";
    h.engine.scripts.load_source("pauser", src).unwrap();
    h.engine.ctx().spawn_scripted("pauser", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
    let mut ends = Vec::new();
    for _ in 0..7 {
        h.step();
        let heard = render(&mut out, 800);
        ends.push(heard[799]);
    }
    assert!(h.engine.scripts.take_errors().is_empty());
    // Both, then the music alone, then the voice alone, then both again.
    let near = |a: f32, b: f32| (a - b).abs() < 1e-6;
    assert!(near(ends[0], 0.4) && near(ends[1], 0.2) && near(ends[2], 0.2), "{ends:?}");
    assert!(near(ends[3], 0.2) && near(ends[4], 0.2) && near(ends[5], 0.4) && near(ends[6], 0.4), "{ends:?}");
    assert!(h.engine.audio.bus_paused(Bus::Effects) == false && !h.engine.audio.bus_paused(Bus::Music));
}
