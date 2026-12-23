//! Particles carried by the fluid (SPEC.md sections 11 and 12): a kind
//! with `fluid` above 0 follows the fluid's velocity by that much, so embers ride the smoke;
//! a kind without it does not.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::fluid::FluidSettings;
use voidlith::gfx::particles::{ParticleKind, Spawn};

const W: u32 = 96;
const H: u32 = 64;
const CARRIED: u8 = 1;
const LOOSE: u8 = 2;

fn renderer(fluid: bool) -> Headless {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.lighting = false;
    if fluid {
        h.renderer.settings.fluid = Some(FluidSettings::default());
    }
    // Weightless, no drag, through everything: only the fluid can move them.
    let floating = ParticleKind { gravity: 0.0, drag: 0.0, collide: false, fade_ticks: 0.0, ..Default::default() };
    h.renderer.particles.set_kind(CARRIED, ParticleKind { fluid: 1.0, ..floating });
    h.renderer.particles.set_kind(LOOSE, floating);
    h
}

/// A frame of one tick with the camera on the middle, pushing the fluid right round
/// (40, 32) while `push`.
fn frame(h: &mut Headless, push: bool) {
    h.renderer.sim_steps = 1;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(48.0, 32.0));
    if push {
        f.fluid_impulse(Vec2::new(40.0, 32.0), Vec2::new(0.15, 0.0), 24.0);
    }
    drop(f);
    h.render();
}

fn spawn(h: &mut Headless, kind: u8) {
    h.renderer.particles.spawn(Spawn { pos: Vec2::new(40.0, 32.0), vel: Vec2::ZERO, rgb: [255, 255, 255], life: 600.0, kind });
}

/// Where the living particle of a kind is.
fn at(h: &Headless, kind: u8) -> Vec2 {
    h.renderer.read_particles().iter().find(|p| p.kind == kind).map(|p| p.pos).expect("the particle lives")
}

#[test]
fn a_carried_particle_rides_the_flow_and_another_kind_stays() {
    let mut h = renderer(true);
    // The flow builds up first.
    for _ in 0..20 {
        frame(&mut h, true);
    }
    spawn(&mut h, CARRIED);
    spawn(&mut h, LOOSE);
    for _ in 0..20 {
        frame(&mut h, true);
    }
    let (carried, loose) = (at(&h, CARRIED), at(&h, LOOSE));
    assert!(carried.x > 46.0 && (carried.y - 32.0).abs() < 4.0, "carried right with the flow: {carried}");
    assert_eq!(loose, Vec2::new(40.0, 32.0), "the other kind stays where it was");
    // Its velocity is the flow's there, near enough.
    let flow = h.renderer.read_fluid().unwrap();
    let cell = ((carried.x as i32 + 8) as u32, (carried.y as i32 + 8) as u32);
    let fv = flow.velocity[(cell.1 * flow.size.0 + cell.0) as usize];
    let pv = h.renderer.read_particles().iter().find(|p| p.kind == CARRIED).unwrap().vel;
    assert!(pv.x > 0.0 && (pv.x - fv[0]).abs() < 0.2, "particle {pv}, flow {fv:?}");
}

#[test]
fn with_the_fluid_off_a_carried_kind_is_not_moved() {
    let mut h = renderer(false);
    spawn(&mut h, CARRIED);
    for _ in 0..30 {
        frame(&mut h, true);
    }
    assert_eq!(at(&h, CARRIED), Vec2::new(40.0, 32.0));
}

#[test]
fn a_still_fluid_holds_a_carried_particle_still() {
    let mut h = renderer(true);
    spawn(&mut h, CARRIED);
    for _ in 0..30 {
        frame(&mut h, false);
    }
    assert_eq!(at(&h, CARRIED), Vec2::new(40.0, 32.0));
}

#[test]
fn toggling_fluid_off_and_back_on_rebinds_particle_simulation() {
    let mut h = renderer(true);
    for _ in 0..15 {
        frame(&mut h, true);
    }
    spawn(&mut h, CARRIED);
    for _ in 0..10 {
        frame(&mut h, true);
    }
    let after_on = at(&h, CARRIED);
    assert!(after_on.x > 41.0, "fluid should carry the particle: {after_on}");

    // Turn fluid off: psim_bg rebinds back to the stand-in velocity texture.
    h.renderer.settings.fluid = None;
    let stopped_vel_before = h.renderer.read_particles().iter().find(|p| p.kind == CARRIED).unwrap().vel;
    for _ in 0..5 {
        frame(&mut h, true);
    }
    let stopped_vel_after = h.renderer.read_particles().iter().find(|p| p.kind == CARRIED).unwrap().vel;
    assert_eq!(stopped_vel_after, stopped_vel_before, "with fluid off the particle velocity should stay unchanged");

    // Turn fluid back on: psim_bg rebinds to the fluid velocity texture again.
    h.renderer.settings.fluid = Some(FluidSettings::default());
    for _ in 0..15 {
        frame(&mut h, true);
    }
    let after_rebind = at(&h, CARRIED);
    assert!(after_rebind.x > after_on.x, "particle should continue moving once fluid is re-enabled: {after_rebind} vs {after_on}");
}
