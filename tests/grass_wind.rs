//! Tall grass in the wind (SPEC.md 8.6): two rows of 12 tufts drawn on the GPU at 144 frames a
//! second over a 60-tick world, each tuft's tip followed from frame to frame.

use glam::{IVec2, UVec2};
use voidlith::gfx::{GrassLook, LayerCfg};
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::sim::{Meadow, MeadowPlan};

const LAYER: u8 = 1;
const REED: [&str; 12] = ["..Y..", ".GGG.", "..G..", ".GG..", "..GG.", "..G..", ".GG..", "..G..", "..GG.", ".GGG.", "GGGGG", "GGGGG"];
const TIP: [u8; 3] = [0xfd, 0xf0, 0x7a];
const STEM: [u8; 3] = [0x3f, 0x8a, 0x3a];
const ROWS: [i32; 2] = [40, 26];
const XS: std::ops::Range<i32> = 0..12;

fn column(i: i32) -> i32 {
    10 + i * 16
}

struct Field {
    h: Headless,
    id: voidlith::gfx::MeadowId,
}

fn field(wind: Vec2, gust: f32) -> Field {
    let cfg = GfxConfig { virtual_size: (200, 48), guard: 8, max_sprites: 512, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.set_layer(LAYER, LayerCfg { y_sort: true, ..Default::default() });
    (h.renderer.settings.wind, h.renderer.settings.gust) = (wind, gust);
    let reed = h.renderer.sprite_from_rows(&REED, &[('G', 0x3f8a3a), ('Y', 0xfdf07a)], (2, 12));
    let bases: Vec<(i32, i32)> = ROWS.iter().flat_map(|&y| XS.map(move |i| (column(i), y))).collect();
    let (min, max) = (IVec2::new(0, 0), IVec2::new(200, 48));
    let size = (max - min).as_uvec2();
    let plan = MeadowPlan::new(0, min, size).spacing(UVec2::new(1, 1)).density(1.0).footing(0);
    let meadow = Meadow::bake(&plan, |x, y| if bases.contains(&(x as i32, y as i32 + 1)) { [0, 200, 0, 255] } else { [0, 0, 0, 255] }).unwrap();
    assert_eq!(meadow.tufts().len(), bases.len());
    let id = h.renderer.add_meadow(&meadow, LAYER, &[reed]).unwrap();
    Field { h, id }
}

fn rgb(img: &(u32, u32, Vec<u8>), x: i32, y: i32) -> [u8; 3] {
    let i = ((y as u32 * img.0 + x as u32) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

/// Every tuft's tip, as pixels from its base, in a frame drawn `ticks` (a fraction of a tick
/// included) after tick 1000; and whether every base row is where it was planted.
fn frame(f: &mut Field, ticks: f64) -> (Vec<i32>, bool) {
    let tick = 1000 + ticks.floor() as u64;
    drawn(f, tick, tick, ticks.fract() as f32)
}

fn drawn(f: &mut Field, tick: u64, world_tick: u64, alpha: f32) -> (Vec<i32>, bool) {
    f.h.renderer.set_time(tick, alpha, 60.0);
    f.h.renderer.set_world_tick(world_tick);
    let mut fr = f.h.renderer.begin_frame();
    fr.camera(Vec2::new(100.0, 24.0));
    fr.grass(f.id, GrassLook::default());
    f.h.render();
    let img = f.h.renderer.read_final();
    let mut tips = Vec::new();
    let mut anchored = true;
    for &y in &ROWS {
        for i in XS {
            let x = column(i);
            let tip = (-8..=8).find(|d| rgb(&img, x + d, y - 12) == TIP).unwrap_or_else(|| panic!("no tip above ({x}, {y})"));
            tips.push(tip);
            anchored &= (-2..=2).all(|d| rgb(&img, x + d, y - 1) == STEM) && rgb(&img, x - 3, y - 1) != STEM && rgb(&img, x + 3, y - 1) != STEM;
        }
    }
    (tips, anchored)
}

struct Motion {
    sub_tick_changes: usize,
    tip_moves: usize,
    lockstep: f64,
    rows_identical: bool,
    neighbour_corr: f64,
    longest_still_s: f64,
    quick_reversals: usize,
    anchored: bool,
}

/// Six seconds of frames at 144 a second over a 60-tick world.
fn motion(wind: Vec2, gust: f32) -> Motion {
    let mut f = field(wind, gust);
    let frames: Vec<(f64, Vec<i32>, bool)> = (0..864).map(|k| k as f64 * 60.0 / 144.0).map(|t| { let (tips, ok) = frame(&mut f, t); (t, tips, ok) }).collect();
    let n = frames[0].1.len();
    let per_row = XS.len();
    let (mut sub_tick_changes, mut tip_moves, mut together, mut alone) = (0, 0, 0, 0);
    for w in frames.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if a.1 != b.1 && a.0.floor() == b.0.floor() {
            sub_tick_changes += 1;
        }
        for i in 0..n {
            if a.1[i] != b.1[i] {
                tip_moves += 1;
                let col = i % per_row;
                let next = if col + 1 < per_row { i + 1 } else { i - 1 };
                if a.1[next] != b.1[next] { together += 1 } else { alone += 1 }
            }
        }
    }
    let series = |i: usize| frames.iter().map(|f| f.1[i] as f64).collect::<Vec<_>>();
    let corr = |a: &[f64], b: &[f64]| {
        let (ma, mb) = (a.iter().sum::<f64>() / a.len() as f64, b.iter().sum::<f64>() / b.len() as f64);
        let cov: f64 = a.iter().zip(b).map(|(x, y)| (x - ma) * (y - mb)).sum();
        let (va, vb): (f64, f64) = (a.iter().map(|x| (x - ma).powi(2)).sum(), b.iter().map(|y| (y - mb).powi(2)).sum());
        if va == 0.0 || vb == 0.0 { 1.0 } else { cov / (va * vb).sqrt() }
    };
    let pairs: Vec<f64> = (0..per_row - 1).map(|c| corr(&series(c), &series(c + 1))).collect();
    let longest_still_s = (0..n)
        .map(|i| {
            let s = series(i);
            let (mut best, mut run) = (0, 0);
            for w in s.windows(2) {
                run = if w[0] == w[1] { run + 1 } else { 0 };
                best = best.max(run);
            }
            best as f64 / 144.0
        })
        .fold(0.0, f64::max);
    Motion {
        sub_tick_changes,
        tip_moves,
        lockstep: together as f64 / (together + alone).max(1) as f64,
        rows_identical: (0..per_row).all(|c| series(c) == series(c + per_row)),
        neighbour_corr: pairs.iter().sum::<f64>() / pairs.len() as f64,
        longest_still_s,
        quick_reversals: (0..n)
            .map(|i| {
                let s = series(i);
                let moves: Vec<(usize, f64)> = s.windows(2).enumerate().filter(|(_, w)| w[0] != w[1]).map(|(k, w)| (k, w[1] - w[0])).collect();
                moves.windows(2).filter(|m| m[1].0 - m[0].0 < 6 && m[0].1 * m[1].1 < 0.0).count()
            })
            .sum(),
        anchored: frames.iter().all(|f| f.2),
    }
}

#[test]
fn a_gusty_meadow_moves_between_ticks_tuft_by_tuft_with_its_bases_planted() {
    let m = motion(Vec2::new(1.2, 0.0), 0.4);
    assert!(m.anchored, "every base row stays where it was planted");
    assert!(m.sub_tick_changes > 100, "frames between two ticks show the grass moving: {}", m.sub_tick_changes);
    assert!(m.tip_moves > 220, "24 tufts move their tips often in 6 s: {}", m.tip_moves);
    assert!(m.longest_still_s < 3.0, "no tuft stands still for half the run: {:.2} s", m.longest_still_s);
    assert!(m.lockstep < 0.25, "a tuft's tip mostly moves without its neighbour's: {:.2}", m.lockstep);
    assert!(m.neighbour_corr < 0.8 && !m.rows_identical, "neighbours and rows sway out of step: {:.2}", m.neighbour_corr);
    assert!(m.quick_reversals * 100 < m.tip_moves, "a tip does not flicker back and forth: {} of {}", m.quick_reversals, m.tip_moves);
}

#[test]
fn a_steady_wind_still_stirs_the_meadow() {
    let m = motion(Vec2::new(1.2, 0.0), 0.0);
    assert!(m.anchored);
    assert!(m.tip_moves > 220 && m.longest_still_s < 3.0, "{} tip moves, longest still {:.2} s", m.tip_moves, m.longest_still_s);
}

#[test]
fn no_wind_leaves_the_meadow_still() {
    let m = motion(Vec2::ZERO, 0.4);
    assert_eq!(m.tip_moves, 0);
}

#[test]
fn a_held_world_holds_the_stir() {
    let mut f = field(Vec2::new(1.2, 0.0), 0.4);
    let held = drawn(&mut f, 400, 40, 1.0);
    assert_eq!(held, drawn(&mut f, 500, 40, 1.0), "the game's tick goes on, the world's does not");
    assert_ne!(held.0, drawn(&mut f, 500, 70, 1.0).0, "and the stir does move with the world");
}
