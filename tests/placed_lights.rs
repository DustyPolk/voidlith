//! Lights the game state holds (SPEC.md sections 9.4, 15.2 and 15.4):
//! lights placed with `ctx.lights` and spot lights carried by actors are part of the game's
//! state, so a rewind puts them back as they were, and the engine draws them every frame.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::lights::LightId;
use voidlith::gfx::{BufferView, LightKind};

const W: u32 = 160;
const H: u32 = 96;

fn config() -> Config {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    cfg
}

/// A dark room: rock floor and ceiling, a wall on each side, a lit back wall to show light.
fn room(ctx: &mut Ctx) {
    let s = &mut ctx.gfx.settings;
    s.lighting = true;
    s.ambient = Color::linear(0.02, 0.02, 0.03);
    (s.sky_top, s.sky_bottom) = (Color::BLACK, Color::BLACK);
    let t = ctx.world.create_terrain(W + 16, H + 16, Vec2::new(-8.0, -8.0), 10);
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32 - 8, y as i32 - 8);
        (y >= 80 || y < 8 || x < 6 || x >= W as i32 - 6).then_some(([120, 110, 100, 255], Material::Rock))
    });
    ctx.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([180, 180, 190]));
}

/// A guard at the middle of the room with a lantern: a spot shining right.
fn guard() -> Actor {
    Actor {
        gravity: 0.0,
        collides: false,
        height: 16.0,
        light_radius: 70.0,
        light_color: Color::hex(0xffd890),
        light_intensity: 1.6,
        light_angle: 0.35,
        light_dir: Vec2::X,
        ..Actor::at(Vec2::new(80.0, 80.0))
    }
}

/// A placed light that drifts right a pixel a tick, and a guard whose lantern turns.
#[derive(Clone)]
struct Lamps {
    lamp: LightId,
    guard: ActorId,
}

impl Lamps {
    fn init(ctx: &mut Ctx) -> Self {
        room(ctx);
        let lamp = ctx.lights.place(Light::point(Vec2::new(20.0, 30.0), 40.0).color(Color::hex(0x90b0ff)).intensity(1.5)).unwrap();
        Lamps { lamp, guard: ctx.actors.spawn(guard()).unwrap() }
    }
}

impl Game for Lamps {
    fn update(&mut self, ctx: &mut Ctx) {
        let pos = ctx.lights.get(self.lamp).map(|l| l.pos);
        if let Some(pos) = pos {
            ctx.lights.move_to(self.lamp, pos + Vec2::X);
        }
        let g = ctx.actors.get_mut(self.guard).unwrap();
        g.light_dir = Vec2::from_angle(0.05).rotate(g.light_dir);
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
}

#[test]
fn a_placed_light_and_a_carried_spot_come_back_with_a_rewind() {
    let mut h = HeadlessGame::new(&config(), 1, Lamps::init).unwrap();
    for _ in 0..30 {
        h.step();
    }
    let (lamp, guard) = (h.engine.game.lamp, h.engine.game.guard);
    let saved = h.engine.snapshot();
    let hash = h.engine.state_hash();
    let (lamp_then, dir_then) = (*h.engine.lights.get(lamp).unwrap(), h.engine.actors.get(guard).unwrap().light_dir);
    for _ in 0..30 {
        h.step();
    }
    assert_ne!(h.engine.lights.get(lamp).unwrap().pos, lamp_then.pos, "the lamp moved on");
    assert_ne!(h.engine.actors.get(guard).unwrap().light_dir, dir_then, "the lantern turned");
    // Taken away, and another placed in its slot under a new handle.
    assert!(h.engine.lights.remove(lamp));
    let other = h.engine.lights.place(Light::point(Vec2::ZERO, 5.0)).unwrap();
    assert_ne!(h.engine.state_hash(), hash);

    h.engine.restore(&saved).unwrap();
    assert_eq!(h.engine.lights.get(lamp), Some(&lamp_then), "the lamp is back where it was, by its old handle");
    assert_eq!(h.engine.lights.get(other), None, "the light placed after the snapshot is gone");
    assert_eq!(h.engine.lights.len(), 1);
    assert_eq!(h.engine.actors.get(guard).unwrap().light_dir, dir_then, "the lantern points where it did");
    assert_eq!(h.engine.state_hash(), hash);
}

#[test]
fn a_stale_handle_changes_nothing() {
    let mut h = HeadlessGame::new(&config(), 1, Lamps::init).unwrap();
    let lamp = h.engine.game.lamp;
    let mut ctx = h.engine.ctx();
    assert!(ctx.lights.remove(lamp));
    let other = ctx.lights.place(Light::point(Vec2::new(50.0, 50.0), 30.0)).unwrap();
    assert!(!ctx.lights.move_to(lamp, Vec2::ZERO) && !ctx.lights.set(lamp, Light::point(Vec2::ZERO, 1.0)) && !ctx.lights.remove(lamp));
    assert_eq!(ctx.lights.get(other).unwrap().pos, Vec2::new(50.0, 50.0), "the light in its slot is untouched");
}

/// The light buffer at a view pixel, its three channels summed.
fn light(h: &HeadlessGame<impl Game>, x: u32, y: u32) -> u32 {
    let (w, _, px) = h.engine.renderer.read_buffer(BufferView::Light);
    let i = ((y * w + x) * 4) as usize;
    px[i] as u32 + px[i + 1] as u32 + px[i + 2] as u32
}

/// A room lit only by the engine: one placed light and the guard's lantern, which the game
/// never passes to `frame.light`.
#[derive(Clone)]
struct Still {
    guard: ActorId,
}

impl Still {
    fn init(ctx: &mut Ctx) -> Self {
        room(ctx);
        ctx.lights.place(Light::point(Vec2::new(24.0, 24.0), 36.0).color(Color::hex(0x90b0ff)).intensity(1.5)).unwrap();
        Still { guard: ctx.actors.spawn(guard()).unwrap() }
    }
}

impl Game for Still {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
}

#[test]
fn the_engine_draws_placed_lights_and_carried_spots() {
    let mut h = HeadlessGame::new(&config(), 4, Still::init).unwrap();
    h.step();
    std::fs::create_dir_all("target/shots/67c1").unwrap();
    h.save_final("target/shots/67c1/lantern_right.png").unwrap();
    // The lantern hangs at the guard's chest (y 70): ahead of it is lit, behind it dark.
    let (ahead, behind) = (light(&h, 120, 72), light(&h, 40, 72));
    assert!(ahead > behind + 100, "lit ahead of the lantern: {ahead} against {behind} behind");
    // The placed light, in the top left corner, far from the lantern.
    let (corner, dark) = (light(&h, 24, 24), light(&h, 80, 24));
    assert!(corner > dark + 100, "the placed light: {corner} against {dark}");

    // The lantern turned round: the sides swap.
    let guard = h.engine.game.guard;
    h.engine.actors.get_mut(guard).unwrap().light_dir = -Vec2::X;
    h.render();
    h.save_final("target/shots/67c1/lantern_left.png").unwrap();
    assert!(light(&h, 40, 72) > light(&h, 120, 72) + 100, "lit on the left once turned");

    // Removed, the placed light is no longer drawn.
    let id = h.engine.lights.iter().next().unwrap().0;
    h.engine.lights.remove(id);
    h.render();
    assert!(light(&h, 24, 24) < corner, "the corner is darker without it");
}

/// A scripted guard that places a lamp, and keeps its handle in a var, and turns its lantern
/// a little every tick.
#[cfg(feature = "lua")]
const WATCHMAN: &str = "return {
    spawn = function(self)
        self.vars.lamp = world.lights.place(vec2(30, 30), { radius = 30, color = 0x90b0ff, dir = vec2(0, 1), angle = 0.6 })
        self:light(60, 0xffd890, 1.5)
        self:aim_light(vec2(1, 0), 0.4)
        self.vars.turn = 0
    end,
    update = function(self)
        self.vars.turn += 0.05
        self:aim_light(vec2(math.cos(self.vars.turn), math.sin(self.vars.turn)))
        world.lights.move(self.vars.lamp, vec2(30 + self.vars.turn * 10, 30))
        if self.vars.turn > 2 and self.vars.turn < 2.04 then
            world.lights.remove(self.vars.lamp)
        end
    end,
}";

#[cfg(feature = "lua")]
#[derive(Clone)]
struct Watch {
    guard: ActorId,
}

#[cfg(feature = "lua")]
impl Watch {
    fn init(ctx: &mut Ctx) -> Self {
        room(ctx);
        ctx.hot_reload.enabled = false;
        ctx.scripts.load_source("watchman", WATCHMAN).unwrap();
        Watch { guard: ctx.spawn_scripted("watchman", guard()).unwrap() }
    }
}

impl Game for Watch {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
}

#[cfg(feature = "lua")]
#[test]
fn lua_places_lights_and_turns_its_lantern_and_a_rewind_puts_both_back() {
    let mut h = HeadlessGame::new(&config(), 1, Watch::init).unwrap();
    let guard = h.engine.game.guard;
    let lamp = h.engine.lights.iter().next().map(|(id, l)| (id, *l)).expect("the script placed a lamp");
    assert!(matches!(lamp.1.kind, LightKind::Spot { .. }), "a spot, as asked");
    assert_eq!(h.engine.actors.get(guard).unwrap().light_angle, 0.4);
    for _ in 0..20 {
        h.step();
    }
    let saved = h.engine.snapshot();
    let hash = h.engine.state_hash();
    let (pos, dir) = (h.engine.lights.get(lamp.0).unwrap().pos, h.engine.actors.get(guard).unwrap().light_dir);
    assert!(pos.x > 39.0, "the script moved it: {pos}");
    assert!((dir - Vec2::from_angle(1.0)).length() < 1e-4, "the script turned it: {dir}");
    assert_eq!(h.engine.actors.get(guard).unwrap().light_angle, 0.4, "turning keeps the angle");
    let removed_at = |h: &mut HeadlessGame<Watch>| {
        let mut gone = None;
        for i in 0..30 {
            h.step();
            if gone.is_none() && h.engine.lights.is_empty() {
                gone = Some(i);
            }
        }
        gone
    };
    let first = removed_at(&mut h);
    assert!(first.is_some(), "the script removed it");
    h.engine.restore(&saved).unwrap();
    assert_eq!(h.engine.lights.get(lamp.0).map(|l| l.pos), Some(pos));
    assert_eq!(h.engine.state_hash(), hash);
    assert_eq!(removed_at(&mut h), first, "the replay from there removes it again, at the same tick");
    assert!(h.engine.scripts.take_errors().is_empty());
}
