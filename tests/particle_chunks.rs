//! Particles die when their life runs out, though the simulation and the draw skip the chunks
//! of the rings that can no longer hold a living particle (SPEC.md section 11.1): mixed lives,
//! short last chunks, every kind of shatter, assembling sprites and frames of 0 to 3 steps.
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::particles::{Impulse, ParticleKind, Shatter, Spawn};

fn block(h: &mut Headless, w: u32, hgt: u32) -> Sprite {
    let rgba: Vec<u8> = (0..w * hgt).flat_map(|i| [100 + (i % 100) as u8, 80, 60, 255]).collect();
    h.renderer.sprite_from_rgba(w, hgt, &rgba, (0, 0))
}

fn step(h: &mut Headless, steps: u32) {
    h.renderer.sim_steps = steps;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(48.0, 32.0));
    h.render();
}

#[test]
fn no_particle_is_left_alive_in_a_skipped_chunk() {
    let cfg = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 64, max_particles: 3000, max_streaks: 1500, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let floating = ParticleKind { gravity: 0.0, drag: 0.0, collide: false, fade_ticks: 0.0, ..Default::default() };
    h.renderer.particles.set_kind(1, floating);
    h.renderer.particles.set_kind(2, ParticleKind { streak: 3.0, ..floating });
    h.renderer.particles.set_kind(3, ParticleKind { hit_life: 2.0, ..Default::default() });
    let big = block(&mut h, 20, 16);
    let mut seed = 1u32;
    let mut rnd = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / 16_777_216.0
    };
    for burst in 0..4 {
        let mut frames = 0;
        for i in 0..120 {
            for _ in 0..(40.0 * rnd()) as usize {
                let kind = 1 + (rnd() * 3.0) as u8;
                let life = rnd() * 90.0 + 0.3;
                h.renderer.particles.spawn(Spawn { pos: Vec2::new(rnd() * 96.0, rnd() * 64.0), vel: Vec2::ZERO, rgb: [255; 3], life, kind });
            }
            if i % 9 == 0 {
                let impulse = match (i / 9 + burst) % 4 {
                    0 => Impulse::Crumble { row_delay: 3.5 },
                    1 => Impulse::BlowAway { wind: Vec2::new(0.1, -0.05) },
                    2 => Impulse::BlowAway { wind: Vec2::new(-7.0, 0.0) },
                    _ => Impulse::Explode { origin: Vec2::ZERO, speed: 1.0 },
                };
                h.renderer.shatter(Shatter::sprite(big, Vec2::new(30.0, 20.0)).impulse(impulse).kind(1).life(25.5).seed(i));
            }
            if i % 13 == 0 {
                h.renderer.assemble(Shatter::sprite(big, Vec2::new(30.0, 20.0)).kind(1).seed(i), 40);
            }
            let steps = [1, 1, 3, 0, 2][i as usize % 5];
            frames += steps;
            step(&mut h, steps);
        }
        assert!(!h.renderer.read_particles().is_empty());
        // Long enough for everything to die, by the GPU's own count of life.
        for _ in 0..200 {
            step(&mut h, 3);
        }
        let left = h.renderer.read_particles();
        assert!(left.is_empty(), "burst {burst} after {frames} steps: {} still alive, first {:?}", left.len(), left.first());
        assert!(!h.renderer.particles.streaks_drawn(), "the streak chunks died");
    }
}
