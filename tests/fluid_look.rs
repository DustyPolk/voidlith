//! The fluid's look and what feeds it (SPEC.md section 12): dye drawn
//! through a colour ramp over the lit picture, hot dye glowing, and impacts and explosions
//! pushing the fluid and leaving a hot puff when it is on.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::fluid::{FluidLook, FluidSettings, FluidState};

const W: u32 = 96;
const H: u32 = 64;

fn cfg() -> GfxConfig {
    GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() }
}

/// One frame with `dye` emitted at the middle (or none), and the final image.
fn draw(h: &mut Headless, dye: Option<[f32; 4]>) -> (u32, u32, Vec<u8>) {
    h.renderer.sim_steps = 1;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(48.0, 32.0));
    if let Some(d) = dye {
        f.fluid_emit(Vec2::new(48.0, 32.0), d, 8.0);
    }
    drop(f);
    h.render();
    h.renderer.read_final()
}

fn rgb(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn brightness(c: [u8; 3]) -> u32 {
    c.iter().map(|&v| v as u32).sum()
}

#[test]
fn dye_is_drawn_over_the_picture_by_the_ramp_and_hot_dye_glows() {
    let renderer = |look: FluidLook| {
        let mut h = Headless::new(cfg(), 1).unwrap();
        h.renderer.settings.sky_top = Color::hex(0x202030);
        h.renderer.settings.sky_bottom = Color::hex(0x202030);
        h.renderer.settings.fluid = Some(FluidSettings { look, ..Default::default() });
        h
    };
    let mut h = renderer(FluidLook::smoke());
    let bare = draw(&mut h, None);
    let smoke = draw(&mut h, Some([1.0, 0.0, 0.0, 0.0]));
    assert_eq!(rgb(&bare, 48, 32), [32, 32, 48], "the sky alone");
    assert_ne!(rgb(&smoke, 48, 32), rgb(&bare, 48, 32), "the smoke covers it");
    assert_eq!(rgb(&smoke, 4, 4), rgb(&bare, 4, 4), "nothing where there is no dye");
    // Fire: the same density, hot, is much brighter than cold, and warm in colour.
    let mut h = renderer(FluidLook::fire());
    let cold = draw(&mut h, Some([1.0, 0.0, 0.0, 0.0]));
    let mut h = renderer(FluidLook::fire());
    let hot = draw(&mut h, Some([1.0, 1.0, 0.0, 0.0]));
    let (c, f) = (rgb(&cold, 48, 32), rgb(&hot, 48, 32));
    let [r, g, b] = f.map(u32::from);
    assert!(brightness(f) > brightness(c) * 2 && r >= g && g > b + 20, "hot {f:?}, cold {c:?}");
    // Poison is green, magic violet.
    let mut h = renderer(FluidLook::poison());
    let g = rgb(&draw(&mut h, Some([1.0, 0.0, 0.0, 0.0])), 48, 32);
    assert!(g[1] > g[0] && g[1] > g[2], "{g:?}");
    let mut h = renderer(FluidLook::magic());
    let m = rgb(&draw(&mut h, Some([1.0, 0.0, 0.0, 0.0])), 48, 32);
    assert!(m[2] > m[1] && m[0] > m[1], "{m:?}");
}

/// A game that sets off an impact at tick 3, and an explosion in the terrain at tick 3 when
/// `explode`.
#[derive(Clone, Default)]
struct Blasts {
    explode: bool,
}

impl Blasts {
    fn init(ctx: &mut Ctx) -> Self {
        let t = ctx.world.create_terrain(W + 16, H + 16, Vec2::new(-8.0, -8.0), 10);
        t.generate_materials(|_, y| (y >= 64).then_some(([90, 80, 70, 255], Material::Rock)));
        Blasts::default()
    }
}

impl Game for Blasts {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 3 {
            if self.explode {
                ctx.world.terrain.as_mut().unwrap().explode(Vec2::new(70.0, 50.0), 4.0, 0, |_| {});
            } else {
                ctx.impact(Impact::at(Vec2::new(30.0, 30.0)));
            }
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(48.0, 32.0));
    }
}

fn game(fluid: bool, explode: bool) -> HeadlessGame<Blasts> {
    let mut config = Config::new("fluid look");
    config.gfx = cfg();
    let mut h = HeadlessGame::new(&config, 1, Blasts::init).unwrap();
    if fluid {
        h.engine.renderer.settings.fluid = Some(FluidSettings::default());
    }
    h.engine.game.explode = explode;
    h
}

/// The dye's density and the flow's speed near a view point.
fn near(s: &FluidState, at: Vec2, r: i32) -> (f32, f32) {
    let (mut dye, mut speed) = (0.0f32, 0.0f32);
    for dy in -r..=r {
        for dx in -r..=r {
            let (x, y) = (at.x as i32 + 8 + dx, at.y as i32 + 8 + dy);
            let i = (y as u32 * s.size.0 + x as u32) as usize;
            dye = dye.max(s.dye[i][0]);
            speed = speed.max(Vec2::from(s.velocity[i]).length());
        }
    }
    (dye, speed)
}

#[test]
fn an_impact_and_an_explosion_push_the_fluid_and_leave_a_hot_puff() {
    for (explode, at) in [(false, Vec2::new(30.0, 30.0)), (true, Vec2::new(70.0, 50.0))] {
        let mut h = game(true, explode);
        for _ in 0..5 {
            h.step();
            h.render();
        }
        let s = h.engine.renderer.read_fluid().unwrap();
        let (dye, speed) = near(&s, at, 4);
        assert!(dye > 0.3, "explode {explode}: dye {dye} at the blast");
        assert!(speed > 0.3, "explode {explode}: the blast pushed the flow, {speed}");
        // The puff is hot: it rises.
        let hot = s.dye.iter().map(|d| d[1]).fold(0.0f32, f32::max);
        assert!(hot > 0.3, "a hot puff: {hot}");
    }
}

#[test]
fn with_the_fluid_off_an_impact_leaves_nothing_waiting() {
    let mut h = game(false, false);
    for _ in 0..5 {
        h.step();
        h.render();
    }
    assert!(h.engine.renderer.read_fluid().is_none());
    // Turned on afterwards, the old impact has not been kept for it.
    h.engine.renderer.settings.fluid = Some(FluidSettings::default());
    h.step();
    h.render();
    let s = h.engine.renderer.read_fluid().unwrap();
    assert!(s.dye.iter().all(|d| d[0] == 0.0), "no stale dye");
}
