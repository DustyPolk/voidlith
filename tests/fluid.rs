//! The fluid solver (SPEC.md section 12): dye and a push go in, the flow
//! goes round an obstacle, and the grid covers the internal image, guard band included,
//! shifting with the camera.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::fluid::{FluidSettings, FluidState};

const W: u32 = 96;
const H: u32 = 64;
const GUARD: u32 = 8;

/// A rock block in the middle of the view, x 44..52, y 16..48, and the fluid on.
fn renderer(half: bool) -> Headless {
    let cfg = GfxConfig { virtual_size: (W, H), guard: GUARD, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.lighting = false;
    let t = h.world.create_terrain(W + 2 * GUARD, H + 2 * GUARD, Vec2::new(-(GUARD as f32), -(GUARD as f32)), 10);
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32 - GUARD as i32, y as i32 - GUARD as i32);
        ((44..52).contains(&x) && (16..48).contains(&y)).then_some(([120, 110, 100, 255], Material::Rock))
    });
    h.renderer.settings.fluid = Some(FluidSettings { half, ..Default::default() });
    h
}

/// One frame of `ticks` ticks with the camera at `camera`: a steady wind from the left
/// edge, and with `feed` a puff of dye left of the block.
fn frame(h: &mut Headless, camera: Vec2, ticks: u32, feed: bool) {
    h.renderer.sim_steps = ticks;
    let mut f = h.renderer.begin_frame();
    f.camera(camera);
    if ticks > 0 {
        f.fluid_impulse(Vec2::new(4.0, 32.0), Vec2::new(0.08, 0.0), 40.0);
    }
    if feed {
        f.fluid_emit(Vec2::new(24.0, 32.0), [1.0, 0.0, 0.0, 0.0], 6.0);
    }
    drop(f);
    h.render();
}

const CENTER: Vec2 = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

/// The dye's density at a view pixel.
fn density(s: &FluidState, x: i32, y: i32) -> f32 {
    let c = ((x + GUARD as i32) / s.scale as i32, (y + GUARD as i32) / s.scale as i32);
    s.dye[(c.1 as u32 * s.size.0 + c.0 as u32) as usize][0]
}

/// The dye's density as a grey picture, the rock in red.
fn picture(s: &FluidState, name: &str) {
    let (w, h) = s.size;
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (vx, vy) = ((x * s.scale) as i32 - GUARD as i32, (y * s.scale) as i32 - GUARD as i32);
            let rock = (44..52).contains(&vx) && (16..48).contains(&vy);
            let g = (s.dye[(y * w + x) as usize][0].clamp(0.0, 1.0) * 255.0) as u8;
            px.extend_from_slice(&if rock { [150, 60, 50, 255] } else { [g, g, g, 255] });
        }
    }
    std::fs::create_dir_all("target/shots/60a").unwrap();
    voidlith::headless::save_png(format!("target/shots/60a/{name}.png"), w, h, &px).unwrap();
}

fn total(s: &FluidState) -> f32 {
    s.dye.iter().map(|d| d[0]).sum()
}

#[test]
fn dye_pushed_at_an_obstacle_flows_round_it_and_not_through_it() {
    let mut h = renderer(false);
    // A puff of dye in a wind, for 100 frames: it reaches the block and parts round it.
    for k in 0..100 {
        frame(&mut h, CENTER, 1, k < 80);
    }
    let s = h.renderer.read_fluid().unwrap();
    picture(&s, "dye_at_frame_100");
    // The grid is the internal image, guard band included.
    assert_eq!(s.size, (W + 2 * GUARD, H + 2 * GUARD));
    let sum = |s: &FluidState, xs: std::ops::Range<i32>, ys: &dyn Fn(i32) -> bool| -> f32 { (0..H as i32).filter(|&y| ys(y)).flat_map(|y| xs.clone().map(move |x| (x, y))).map(|(x, y)| density(s, x, y)).sum() };
    // None in the rock.
    let inside = sum(&s, 45..51, &|y| (17..47).contains(&y));
    assert!(inside < 1e-3, "dye in the rock: {inside}");
    // Above and below the block, beside it: it goes round.
    let (above, below) = (sum(&s, 44..56, &|y| y < 16), sum(&s, 44..56, &|y| y >= 48));
    assert!(above > 1.0 && below > 1.0, "{above} above the block, {below} below it");
    // Fifty frames on it is past the block, on its far side.
    for _ in 0..50 {
        frame(&mut h, CENTER, 1, false);
    }
    let s = h.renderer.read_fluid().unwrap();
    picture(&s, "dye_at_frame_150");
    let past = sum(&s, 56..W as i32, &|_| true);
    assert!(past > 0.5 * total(&s), "{past} of {} past the block", total(&s));
    // Nothing is made: there is no more dye than went in.
    assert!(total(&s).is_finite() && total(&s) < 80.0 * 113.0);
    let v = &s.velocity;
    assert!(v.iter().all(|v| v[0].is_finite() && v[1].is_finite() && v[0].abs() < 20.0), "the flow stays tame");
}

#[test]
fn the_grid_shifts_with_the_camera_and_loses_what_leaves_it() {
    let mut h = renderer(false);
    // Dye at rest, no steps: only the shift moves it.
    frame(&mut h, CENTER, 0, true);
    let before = h.renderer.read_fluid().unwrap();
    let centroid = |s: &FluidState| {
        let (mut m, mut x) = (0.0, 0.0);
        for (i, d) in s.dye.iter().enumerate() {
            m += d[0];
            x += d[0] * (i as u32 % s.size.0) as f32;
        }
        x / m
    };
    frame(&mut h, CENTER + Vec2::new(10.0, 0.0), 0, false);
    let after = h.renderer.read_fluid().unwrap();
    let moved = centroid(&after) - centroid(&before);
    assert!((moved + 10.0).abs() < 0.01, "the camera went 10 right, the dye 10 left in the grid: {moved}");
    assert!((total(&after) - total(&before)).abs() < 0.01 * total(&before));
    // Far enough that the dye leaves the grid: it is gone.
    frame(&mut h, CENTER + Vec2::new(200.0, 0.0), 0, false);
    assert!(total(&h.renderer.read_fluid().unwrap()) < 1e-3);
}

#[test]
fn half_resolution_has_a_quarter_of_the_cells_and_works_alike() {
    let mut h = renderer(true);
    for k in 0..150 {
        frame(&mut h, CENTER, 1, k < 80);
    }
    let s = h.renderer.read_fluid().unwrap();
    assert_eq!((s.size, s.scale), (((W + 2 * GUARD) / 2, (H + 2 * GUARD) / 2), 2));
    let past: f32 = (0..H as i32).step_by(2).flat_map(|y| (56..W as i32).step_by(2).map(move |x| (x, y))).map(|(x, y)| density(&s, x, y)).sum();
    assert!(past > 0.5 * total(&s), "{past} of {} past the block", total(&s));
}

#[test]
fn the_fluid_is_off_by_default_and_then_runs_nothing() {
    let cfg = GfxConfig { virtual_size: (W, H), guard: GUARD, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.gpu_timings = true;
    for _ in 0..30 {
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.fluid_emit(Vec2::ZERO, [1.0; 4], 8.0);
        drop(f);
        h.render();
    }
    assert!(h.renderer.settings.fluid.is_none() && h.renderer.read_fluid().is_none());
    h.renderer.flush_gpu_times();
    let fluid = h.renderer.gpu_times.passes().iter().find(|p| p.name == "fluid").unwrap();
    assert_eq!(fluid.mean_ms, 0.0, "no fluid pass ran");
}
