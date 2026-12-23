use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use std::path::Path;

#[derive(Clone)]
struct Follower {
    hero: ActorId,
    at: Vec2,
}

impl Game for Follower {
    fn update(&mut self, ctx: &mut Ctx) {
        let Some(hero) = ctx.actors.get_mut(self.hero) else { return };
        hero.pos.x += 2.0;
        self.at = hero.pos;
        ctx.world.set_level_focus(self.at);
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(self.at);
    }
}

fn follower(world: &str) -> HeadlessGame<Follower> {
    let mut cfg = Config::new("level_stream_view");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() };
    let world = Path::new("tests/assets/tiled/patterns").join(world);
    HeadlessGame::new(&cfg, 1, move |ctx| {
        let hero = ctx.actors.spawn(Actor { survives_level: true, gravity: 0.0, collides: false, ..Actor::at(Vec2::new(5.0, 6.0)) }).unwrap();
        ctx.enter_level(&world, "start").unwrap();
        Follower { hero, at: Vec2::new(20.0, 60.0) }
    })
    .unwrap()
}

#[test]
fn a_camera_on_the_hero_sees_the_same_as_in_the_whole_world() {
    let (mut streamed, mut whole) = (follower("stream.world"), follower("big.world"));
    let mut differing = Vec::new();
    for tick in 0..200 {
        streamed.step();
        whole.step();
        streamed.render();
        whole.render();
        let (w, h, a) = streamed.engine.renderer.read_final();
        let (_, _, b) = whole.engine.renderer.read_final();
        let columns: Vec<u32> = (0..w).filter(|&x| (0..h).any(|y| { let i = ((y * w + x) * 4) as usize; a[i..i + 4] != b[i..i + 4] })).collect();
        if !columns.is_empty() {
            differing.push((tick, streamed.engine.game.at.x, *columns.first().unwrap(), *columns.last().unwrap()));
            if differing.len() == 1 {
                voidlith::headless::save_png("target/tmp/level_stream_view_streamed.png", w, h, &a).unwrap();
                voidlith::headless::save_png("target/tmp/level_stream_view_whole.png", w, h, &b).unwrap();
            }
        }
    }
    println!("(tick, hero x, first and last screen column that differs): {differing:?}");
    assert!(differing.is_empty(), "{} of 200 frames differ from the whole world's", differing.len());
}

