//! Time bubbles over the fluid and over sounds with a place (SPEC.md sections 12 and 16.3): the fluid's step is scaled cell by cell by the rate where it is, so dye
//! in a slow bubble is carried less far and in a frozen one not at all; and a sound played
//! inside a bubble plays at a pitch scaled by its rate, held in a frozen one.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::fluid::{FluidLook, FluidSettings, FluidState};
use voidlith::sim::bubbles::{BubbleShape, Bubbles};

const W: u32 = 96;
const H: u32 = 64;
const GUARD: u32 = 8;
const CENTER: Vec2 = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

/// The top half of the view, guard band included: the bubble the dye at `UP` sits in.
fn top_half() -> BubbleShape {
    BubbleShape::rect(Vec2::new(-100.0, -100.0), Vec2::new(200.0, 31.0))
}
const UP: Vec2 = Vec2::new(16.0, 16.0);
const DOWN: Vec2 = Vec2::new(16.0, 48.0);

/// The fluid on, with smoke's look, and a bubble at `rate` over the top half. In the first
/// frame a wind to the right over the whole grid, and a puff of dye at `UP`, in the bubble,
/// and one at `DOWN`, outside it.
fn smoke(rate: f32) -> (Headless, Bubbles) {
    let cfg = GfxConfig { virtual_size: (W, H), guard: GUARD, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.fluid = Some(FluidSettings { look: FluidLook::smoke(), ..Default::default() });
    let mut bubbles = Bubbles::default();
    assert!(bubbles.set(1, top_half(), rate));
    h.renderer.sim_steps = 0;
    let mut f = h.renderer.begin_frame();
    f.camera(CENTER);
    f.fluid_impulse(CENTER, Vec2::new(0.5, 0.0), 1000.0);
    for at in [UP, DOWN] {
        f.fluid_emit(at, [1.0, 0.0, 0.0, 0.0], 5.0);
    }
    drop(f);
    h.render_with_bubbles(&bubbles);
    (h, bubbles)
}

/// `frames` frames of one step each.
fn run(h: &mut Headless, bubbles: &Bubbles, frames: u32) {
    for _ in 0..frames {
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(CENTER);
        drop(f);
        h.render_with_bubbles(bubbles);
    }
}

/// The dye's density in the grid's cells whose view row is in `rows`, and its centre across.
fn puff(s: &FluidState, rows: std::ops::Range<i32>) -> (f32, f32) {
    let (mut mass, mut x) = (0.0, 0.0);
    for (i, d) in s.dye.iter().enumerate() {
        let (cx, cy) = (i as u32 % s.size.0, i as u32 / s.size.0);
        if rows.contains(&((cy * s.scale) as i32 - GUARD as i32)) {
            mass += d[0];
            x += d[0] * ((cx * s.scale) as f32 - GUARD as f32);
        }
    }
    (mass, x / mass)
}

/// The dye's density as a grey picture with the bubble's lower edge in blue.
fn density_picture(s: &FluidState, name: &str) {
    let (w, h) = s.size;
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let g = (s.dye[(y * w + x) as usize][0].clamp(0.0, 1.0) * 255.0) as u8;
            px.extend_from_slice(&if (y * s.scale) as i32 - GUARD as i32 == 31 { [60, 90, 220, 255] } else { [g, g, g, 255] });
        }
    }
    std::fs::create_dir_all("target/shots/64f").unwrap();
    voidlith::headless::save_png(format!("target/shots/64f/{name}.png"), w, h, &px).unwrap();
}

fn final_picture(h: &Headless, name: &str) {
    let (w, hh, px) = h.renderer.read_final();
    std::fs::create_dir_all("target/shots/64f").unwrap();
    voidlith::headless::save_png(format!("target/shots/64f/{name}.png"), w, hh, &px).unwrap();
}

#[test]
fn dye_in_a_quarter_bubble_is_carried_a_quarter_as_far() {
    let (mut h, bubbles) = smoke(0.25);
    let start = h.renderer.read_fluid().unwrap();
    let (up0, down0) = (puff(&start, 0..32), puff(&start, 32..H as i32));
    density_picture(&start, "quarter_start");
    run(&mut h, &bubbles, 40);
    let s = h.renderer.read_fluid().unwrap();
    density_picture(&s, "quarter_after_40_ticks");
    final_picture(&h, "quarter_after_40_ticks_smoke");
    let (up, down) = (puff(&s, 0..32), puff(&s, 32..H as i32));
    let (slow, open) = (up.1 - up0.1, down.1 - down0.1);
    assert!(open > 12.0, "the dye outside went {open} pixels");
    let share = slow / open;
    assert!((0.2..0.3).contains(&share), "in the bubble {slow}, outside {open}: {share}");
    // Fading is slowed too: the dye in the bubble keeps more of itself.
    assert!(up.0 / up0.0 > down.0 / down0.0, "kept {} in the bubble, {} outside", up.0 / up0.0, down.0 / down0.0);
}

#[test]
fn dye_in_a_frozen_bubble_stays_as_it_is_and_moves_on_when_the_bubble_goes() {
    let (mut h, mut bubbles) = smoke(0.0);
    let start = h.renderer.read_fluid().unwrap();
    run(&mut h, &bubbles, 40);
    let s = h.renderer.read_fluid().unwrap();
    density_picture(&s, "frozen_after_40_ticks");
    final_picture(&h, "frozen_after_40_ticks_smoke");
    // Every cell of the bubble keeps its dye and its flow.
    let rows = s.size.0 as usize * ((GUARD + 28) / s.scale) as usize;
    for i in 0..rows {
        assert_eq!(s.dye[i], start.dye[i], "dye at cell {i}");
        assert_eq!(s.velocity[i], start.velocity[i], "flow at cell {i}");
    }
    let down = puff(&s, 32..H as i32).1 - puff(&start, 32..H as i32).1;
    assert!(down > 12.0, "the dye outside went {down} pixels");
    // The bubble goes: the dye moves on with the flow it kept.
    bubbles.pop(1);
    let before = puff(&s, 0..32).1;
    run(&mut h, &bubbles, 20);
    let after = puff(&h.renderer.read_fluid().unwrap(), 0..32).1;
    assert!(after - before > 6.0, "it went {} pixels once let go", after - before);
}

mod sound {
    use voidlith::audio::{Audio, AudioOutput};
    use voidlith::headless::HeadlessGame;
    use voidlith::prelude::*;
    use voidlith::sim::bubbles::BubbleShape;

    #[derive(Clone)]
    struct Empty;

    impl Empty {
        fn init(_: &mut Ctx) -> Self {
            Empty
        }
    }

    impl Game for Empty {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }

    const RATE: u32 = 48_000;
    const PLACE: Vec2 = Vec2::new(32.0, 18.0);

    fn game() -> (HeadlessGame<Empty>, AudioOutput) {
        let mut cfg = Config::new("test");
        cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
        let (audio, output) = Audio::offline(RATE);
        let mut h = HeadlessGame::with_audio(&cfg, 1, audio, Empty::init).unwrap();
        h.engine.audio.set_listener(PLACE);
        (h, output)
    }

    /// A second of a 480 hertz tone: a wave every 100 samples.
    fn tone() -> Sound {
        Sound::from_samples(RATE, 1, (0..RATE).map(|n| (n as f32 * std::f32::consts::TAU / 100.0).sin() * 0.5).collect()).unwrap()
    }

    /// The next `frames` frames of the left channel.
    fn render(output: &mut AudioOutput, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        output.render(&mut out);
        out.iter().step_by(2).copied().collect()
    }

    /// The pitch of a stretch of sound, in hertz: how often it rises through zero.
    fn hertz(samples: &[f32]) -> f32 {
        samples.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32 * RATE as f32 / samples.len() as f32
    }

    #[test]
    fn a_sound_in_a_half_bubble_plays_an_octave_lower_and_a_frozen_one_holds_it() {
        let (mut h, mut output) = game();
        let tone = tone();
        // Outside any bubble, its own pitch.
        let open = h.engine.audio.play_at(Play::new(&tone).looped(true), PLACE);
        h.step();
        let heard = hertz(&render(&mut output, 9600));
        assert!((heard - 480.0).abs() < 10.0, "{heard} hertz");
        h.engine.audio.stop(open);
        h.step();
        render(&mut output, 800);

        // Played inside a bubble at 0.5: an octave lower.
        assert!(h.engine.time.bubble(1, BubbleShape::circle(PLACE, 20.0), 0.5));
        let voice = h.engine.audio.play_at(Play::new(&tone).looped(true), PLACE);
        h.step();
        let heard = hertz(&render(&mut output, 9600));
        assert!((heard - 240.0).abs() < 10.0, "{heard} hertz");

        // The bubble speeds up to 2: the sound playing in it follows, at twice its pitch.
        assert!(h.engine.time.bubble(1, BubbleShape::circle(PLACE, 20.0), 2.0));
        h.step();
        render(&mut output, 800);
        let heard = hertz(&render(&mut output, 9600));
        assert!((heard - 960.0).abs() < 15.0, "{heard} hertz");

        // Frozen: held, silent, until the bubble lets it go.
        assert!(h.engine.time.bubble(1, BubbleShape::circle(PLACE, 20.0), 0.0));
        h.step();
        render(&mut output, 2400);
        assert!(output.mixer().is_paused(voice));
        assert!(render(&mut output, 4800).iter().all(|&s| s == 0.0), "a held sound is silent");
        // The game pauses it too: when the bubble goes, it stays paused until resumed.
        h.engine.audio.pause(voice);
        assert!(h.engine.time.pop_bubble(1));
        h.step();
        render(&mut output, 800);
        assert!(output.mixer().is_paused(voice), "still paused by the game");
        h.engine.audio.resume(voice);
        h.step();
        render(&mut output, 2400);
        assert!(!output.mixer().is_paused(voice));
        let heard = hertz(&render(&mut output, 9600));
        assert!((heard - 480.0).abs() < 10.0, "back to its own pitch: {heard} hertz");

        // A sound started inside a frozen bubble waits, silent, from the start.
        assert!(h.engine.time.bubble(2, BubbleShape::circle(PLACE, 20.0), 0.0));
        h.engine.audio.stop(voice);
        let waiting = h.engine.audio.play_at(Play::new(&tone).looped(true), PLACE);
        h.step();
        render(&mut output, 2400);
        assert!(output.mixer().is_paused(waiting));
        // A sound without a place is not touched by bubbles.
        let plain = h.engine.audio.play(Play::new(&tone).looped(true));
        h.step();
        render(&mut output, 2400);
        let heard = hertz(&render(&mut output, 9600));
        assert!(!output.mixer().is_paused(plain) && (heard - 480.0).abs() < 10.0, "{heard} hertz");
    }
}
