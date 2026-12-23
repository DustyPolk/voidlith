//! Transitions (SPEC.md section 9.10): a palette fade, a mosaic and wipes,
//! applied by the quantizer, started with one call, on game time or real time, reporting
//! when the picture is covered and when it is clear again.

mod common;

use common::assert_golden;
use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::sim::transition::{Transition, TransitionLook, Wipe};
use voidlith::sim::tween::Ease;

const W: u32 = 96;
const H: u32 = 54;

/// Four ramps of four steps, dark to light, and black.
fn palette() -> Palette {
    let ramps: [&[u32]; 4] = [&[0x3b1020, 0x7a2030, 0xc04040, 0xf08070], &[0x103018, 0x206030, 0x40a050, 0x90e080], &[0x101830, 0x283c70, 0x5078b0, 0x90c0f0], &[0x202020, 0x505050, 0x909090, 0xe0e0e0]];
    let all: Vec<u32> = std::iter::once(0x000000).chain(ramps.iter().flat_map(|r| r.iter().copied())).collect();
    Palette::from_hex(&all).with_ramps(&ramps)
}

/// Four bands of the ramps' lightest colours with a checker on them, under a transition.
fn frame_with(look: TransitionLook) -> (u32, u32, Vec<u8>) {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.set_palette(Some(palette()));
    h.renderer.settings.dither = 0.0;
    h.renderer.settings.sky_top = Color::hex(0x909090);
    h.renderer.settings.sky_bottom = Color::hex(0x909090);
    let mask: Vec<u8> = (0..32u32).flat_map(|x| [(x * 8) as u8, 0, 0, 255]).collect();
    h.renderer.set_transition_mask(32, 1, &mask).unwrap();
    let colours = [0xf08070, 0x90e080, 0x90c0f0, 0xe0e0e0];
    let bands: Vec<Sprite> = colours
        .iter()
        .map(|&c| {
            let rows: Vec<String> = (0..12).map(|y| (0..W).map(|x| if (x / 6 + y / 6) % 2 == 0 { 'a' } else { 'b' }).collect()).collect();
            let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
            h.renderer.sprite_from_rows(&rows, &[('a', c), ('b', 0x909090)], (0, 0))
        })
        .collect();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    for (i, b) in bands.iter().enumerate() {
        f.sprite(*b, Vec2::new(0.0, 3.0 + i as f32 * 12.0)).unlit();
    }
    f.transition(look);
    h.render();
    h.renderer.read_final()
}

fn look(t: Transition) -> TransitionLook {
    // A quarter of the way through: the covering half is half done.
    t.look(t.half_way() as f32 * 0.5)
}

#[test]
fn golden_each_kind_half_way_through_covering() {
    let kinds = [
        Transition::fade(20).ease(Ease::Linear),
        Transition::mosaic(20, 12).ease(Ease::Linear),
        Transition::wipe(20, Wipe::Dither).ease(Ease::Linear),
        Transition::wipe(20, Wipe::Circle(Vec2::new(W as f32 * 0.5, H as f32 * 0.5))).ease(Ease::Linear),
        Transition::wipe(20, Wipe::Mask).ease(Ease::Linear),
    ];
    let shots: Vec<_> = kinds.iter().map(|&t| frame_with(look(t))).collect();
    // Side by side, a column of black between.
    let total = kinds.len() as u32 * (W + 1) - 1;
    let mut img = vec![0u8; (total * H * 4) as usize];
    for (k, (w, h, px)) in shots.iter().enumerate() {
        for y in 0..*h {
            for x in 0..*w {
                let (s, d) = (((y * w + x) * 4) as usize, ((y * total + k as u32 * (W + 1) + x) * 4) as usize);
                img[d..d + 4].copy_from_slice(&px[s..s + 4]);
            }
        }
    }
    assert_golden("tests/golden/transitions.png", total, H, &img);
}

#[test]
fn a_fade_steps_colours_down_their_ramps() {
    let clear = frame_with(TransitionLook::NONE);
    let faded = frame_with(look(Transition::fade(20).ease(Ease::Linear)));
    let pal = palette();
    let at = |img: &(u32, u32, Vec<u8>), x: u32, y: u32| {
        let i = ((y * img.0 + x) * 4) as usize;
        Color::rgb8(img.2[i], img.2[i + 1], img.2[i + 2])
    };
    // The top band's light red, at half brightness, is a darker red of its own ramp: the
    // fade is done before the quantizer, so it lands on palette colours, not a blend.
    let (before, after) = (pal.nearest(at(&clear, 1, 4)), pal.nearest(at(&faded, 1, 4)));
    assert_eq!(before, 4, "the lightest red");
    assert!((1..4).contains(&after), "a darker red of the same ramp, not {after}");
    // With no transition the picture is the same as before transitions existed: nothing in
    // the quantizer changes it.
    assert_eq!(frame_with(TransitionLook::default()).2, clear.2);
}

#[test]
fn wipes_cover_everything_at_the_end_and_nothing_at_the_start() {
    for wipe in [Wipe::Dither, Wipe::Circle(Vec2::new(10.0, 10.0)), Wipe::Mask] {
        let t = Transition::wipe(10, wipe).color(Color::BLACK);
        let covered = frame_with(t.look(10.0));
        assert!(covered.2.chunks_exact(4).all(|p| p[..3] == [0, 0, 0]), "{wipe:?} at half way covers every pixel");
        assert_eq!(frame_with(t.look(0.0)).2, frame_with(TransitionLook::NONE).2, "{wipe:?} at the start covers none");
    }
}

/// Starts a transition in its first update and notes the ticks it was told of half way and
/// of the end.
#[derive(Clone)]
struct Watcher {
    half: Vec<u64>,
    done: Vec<u64>,
    covered: Vec<(u64, f32)>,
    unscaled: bool,
}

impl Watcher {
    fn init(ctx: &mut Ctx) -> Self {
        (ctx.gfx.settings.sky_top, ctx.gfx.settings.sky_bottom) = (Color::hex(0x909090), Color::hex(0x909090));
        Watcher { half: Vec::new(), done: Vec::new(), covered: Vec::new(), unscaled: false }
    }
}

impl Game for Watcher {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        if tick == 0 {
            let started = ctx.fx.transition(Transition::fade(10).hold(4));
            if self.unscaled {
                started.unscaled();
            }
        }
        if ctx.fx.transition_half_way() {
            self.half.push(tick);
        }
        if ctx.fx.transition_done() {
            self.done.push(tick);
        }
        self.covered.push((tick, ctx.fx.transition_amount()));
    }
    fn draw(&self, _: &mut Frame) {}
}

fn config() -> Config {
    let mut cfg = Config::new("transitions");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    cfg
}

#[test]
fn half_way_and_done_are_each_told_to_one_update() {
    let mut h = HeadlessGame::new(&config(), 1, Watcher::init).unwrap();
    for _ in 0..40 {
        h.step();
    }
    let g = &h.engine.game;
    // Started in tick 0, aged at the end of each tick: covered after 10 ticks, held 4, clear after 24.
    assert_eq!(g.half, [10]);
    assert_eq!(g.done, [24]);
    assert!(!h.engine.fx.transition_running());
    let amount = |t: u64| g.covered.iter().find(|c| c.0 == t).unwrap().1;
    assert_eq!(amount(0), 0.0);
    assert!(amount(5) > 0.2 && amount(5) < 0.8, "half way through covering: {}", amount(5));
    for t in 10..=14 {
        assert_eq!(amount(t), 1.0, "covered while it holds, tick {t}");
    }
    assert!(amount(19) > 0.2 && amount(19) < 0.8);
    assert_eq!(amount(24), 0.0);
}

#[test]
fn a_transition_on_real_time_runs_through_hit_stop() {
    let mut h = HeadlessGame::new(&config(), 1, Watcher::init).unwrap();
    h.engine.game.unscaled = true;
    h.step();
    // The game stops for 12 ticks; the transition goes on, and the next update hears of half way.
    h.engine.time.hitstop(12);
    for _ in 0..11 {
        h.step();
    }
    assert!(h.engine.game.half.is_empty(), "no update ran during the hit-stop");
    assert_eq!(h.engine.fx.transition_amount(), 1.0, "but the transition covered the picture");
    for _ in 0..4 {
        h.step();
    }
    assert_eq!(h.engine.game.half.len(), 1, "the first update after the hit-stop is told of half way, once");
    assert!(h.engine.game.done.is_empty());
}

#[test]
fn a_frame_drawn_half_way_through_a_fade_is_black() {
    let mut h = HeadlessGame::new(&config(), 1, Watcher::init).unwrap();
    for _ in 0..11 {
        h.step();
    }
    h.render();
    let (_, _, px) = h.read_output();
    assert!(px.chunks_exact(4).all(|p| p[..3] == [0, 0, 0]), "the fade covers the whole frame");
    for _ in 0..20 {
        h.step();
    }
    h.render();
    let (_, _, px) = h.read_output();
    assert!(px.chunks_exact(4).any(|p| p[..3] != [0, 0, 0]), "and is gone when it is done");
}
