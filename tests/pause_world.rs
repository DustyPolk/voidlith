//! A held world (`Time::pause_world`, SPEC.md section 6): `update` runs
//! every tick and reads input, while the actors, the scripts and the effects on game time
//! stand still; and an actor's `health`, which a script keeps and the game reads.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;

/// Counts its updates, and holds the world from tick 10 to tick 40.
#[derive(Clone)]
struct Holder {
    updates: u32,
    actor: Option<ActorId>,
}

impl Holder {
    fn init(ctx: &mut Ctx) -> Self {
        let actor = ctx.actors.spawn(Actor { gravity: 0.0, collides: false, vel: Vec2::new(1.0, 0.0), ..Actor::at(Vec2::ZERO) });
        Holder { updates: 0, actor }
    }
}

impl Game for Holder {
    fn update(&mut self, ctx: &mut Ctx) {
        self.updates += 1;
        match ctx.time.tick {
            10 => {
                ctx.time.pause_world(true);
                ctx.fx.shake(4.0, 100);
            }
            40 => ctx.time.pause_world(false),
            _ => {}
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

fn config() -> Config {
    let mut cfg = Config::new("pause world");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    cfg
}

#[test]
fn a_held_world_runs_update_and_nothing_else() {
    let mut h = HeadlessGame::new(&config(), 1, Holder::init).unwrap();
    let x = |h: &HeadlessGame<Holder>| h.engine.actors.get(h.engine.game.actor.unwrap()).unwrap().pos.x;
    for _ in 0..11 {
        h.step();
    }
    // Paused in tick 10's update: that tick's world still moved, the next ones do not.
    let (held_at, shake_age) = (x(&h), h.engine.fx.active());
    assert_eq!(held_at, 11.0);
    assert!(h.engine.time.world_paused());
    for _ in 0..29 {
        h.step();
    }
    assert_eq!(x(&h), held_at, "the actor stood still while the world was held");
    assert_eq!(h.engine.game.updates, 40, "update ran every tick");
    assert_eq!(h.engine.time.tick, 40, "and the tick count went on");
    assert_eq!(h.engine.fx.active(), shake_age, "the shake on game time is still there, not aged out");
    // Lifted in tick 40's update: from tick 41 the world moves again.
    for _ in 0..5 {
        h.step();
    }
    assert!(!h.engine.time.world_paused());
    assert_eq!(x(&h), held_at + 4.0);
}

#[test]
fn a_held_world_rewinds_and_hashes_as_held() {
    let mut h = HeadlessGame::new(&config(), 1, Holder::init).unwrap();
    for _ in 0..20 {
        h.step();
    }
    let held = h.engine.state_hash();
    let snap = h.engine.snapshot();
    for _ in 0..30 {
        h.step();
    }
    assert_ne!(h.engine.state_hash(), held);
    h.engine.restore(&snap).unwrap();
    assert!(h.engine.time.world_paused(), "the snapshot keeps the world held");
    assert_eq!(h.engine.state_hash(), held);
}

#[cfg(feature = "lua")]
#[test]
fn a_script_keeps_an_actors_health_and_the_game_reads_it() {
    let mut h = HeadlessGame::new(&config(), 1, Holder::init).unwrap();
    h.engine.hot_reload.enabled = false;
    let src = "return {
        spawn = function(self) self.health = 5 end,
        update = function(self) if time.tick() == 3 then self.health -= 2 end end,
    }";
    h.engine.scripts.load_source("keeper", src).unwrap();
    let id = h.engine.ctx().spawn_scripted("keeper", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
    assert_eq!(h.engine.actors.get(id).unwrap().health, 5.0, "set in spawn");
    for _ in 0..5 {
        h.step();
    }
    assert!(h.engine.scripts.take_errors().is_empty());
    assert_eq!(h.engine.actors.get(id).unwrap().health, 3.0, "and changed by the script, as Rust sees it");
}
