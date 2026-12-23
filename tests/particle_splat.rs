//! From 32 live chunks up the points are splatted: every particle writes itself into its
//! pixel and one triangle draws the pixels (SPEC.md section 11.2). The picture must be the one
//! the point draw leaves, in every scene buffer. The particles write themselves in the last
//! simulation step of the frame, or in a pass of their own in a frame without a step, and the
//! steps must leave them as they do when nothing is splatted.
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::gfx::particles::{Impulse, ParticleKind, ParticleState, Shatter, Spawn};

const FRAMES: u32 = 48;

/// The kind of the crowd.
const CROWD: u8 = 5;

/// What each frame of a crowded scene left.
#[derive(Default)]
struct Run {
    /// Every scene buffer and the final image.
    pictures: Vec<Vec<u8>>,
    /// The bits of every living particle outside the crowd, in slot order.
    particles: Vec<Vec<[u32; 6]>>,
    /// Whether the frame splatted its points.
    splatted: Vec<bool>,
}

/// With `crowd`, 40,000 more particles live far outside the view, which is enough to turn the
/// splat on and changes nothing that can be seen. The first crowd dies in frame 15 and a second
/// comes in frame 24, so the splat goes off and on again. The frames take 0 to 3 steps.
fn frames(crowd: bool) -> Run {
    let cfg = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 64, max_particles: 131_072, max_streaks: 2048, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.wind = Vec2::new(0.4, 0.1);
    let floating = ParticleKind { gravity: 0.0, drag: 0.0, collide: false, fade_ticks: 0.0, ..Default::default() };
    h.renderer.particles.set_kind(1, ParticleKind { layer: 100, ..floating });
    h.renderer.particles.set_kind(2, ParticleKind { layer: 160, fade_ticks: 30.0, emissive: 0.8, ..floating });
    h.renderer.particles.set_kind(3, ParticleKind { layer: 100, wind: 1.0, streak: 3.0, ..floating });
    h.renderer.particles.set_kind(4, ParticleKind { layer: 40, gravity: 0.02, fade_ticks: 12.0, ..floating });
    h.renderer.particles.set_kind(CROWD, floating);
    let rgba: Vec<u8> = (0..20 * 16).flat_map(|i| [60 + (i % 150) as u8, 90, 200, 255]).collect();
    let block = h.renderer.sprite_from_rgba(20, 16, &rgba, (0, 0));
    let mut seed = 7u32;
    let mut rnd = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / 16_777_216.0
    };
    let mut run = Run::default();
    for i in 0..FRAMES {
        // Many to a pixel, of four kinds on three layers, so which one a pixel keeps shows in its colour.
        for n in 0..90u32 {
            let kind = 1 + (rnd() * 4.0) as u8;
            let pos = Vec2::new(30.0 + (rnd() * 28.0).floor() + 0.5, 20.0 + (rnd() * 18.0).floor() + 0.5);
            let vel = if rnd() < 0.5 { Vec2::ZERO } else { Vec2::new(rnd() - 0.5, rnd() - 0.5) };
            let rgb = [(n * 2 + 60) as u8, (i * 5) as u8, 255 - (n * 2) as u8];
            h.renderer.particles.spawn(Spawn { pos, vel, rgb, life: 2.0 + rnd() * 60.0, kind });
        }
        if (i == 0 || i == 24) && crowd {
            // The first crowd lives 21 steps, and frame 15 takes the 22nd.
            let life = if i == 0 { 20.5 } else { 1e9 };
            (0..40_000).for_each(|_| h.renderer.particles.spawn(Spawn { pos: Vec2::splat(-10_000.0), vel: Vec2::ZERO, rgb: [255; 3], life, kind: CROWD }));
        }
        if i == 5 {
            // In front of everything, so the pieces show while they wait to leave.
            h.renderer.shatter(Shatter::sprite(block, Vec2::new(60.0, 40.0)).impulse(Impulse::Crumble { row_delay: 1.5 }).kind(2).life(30.0));
        }
        if i == 6 {
            h.renderer.shatter(Shatter::sprite(block, Vec2::new(34.0, 22.0)).impulse(Impulse::Crumble { row_delay: 1.5 }).kind(4).life(30.0));
        }
        if i == 20 {
            h.renderer.assemble(Shatter::sprite(block, Vec2::new(40.0, 24.0)).kind(1).seed(3), 20);
        }
        h.renderer.sim_steps = [1, 1, 3, 0, 2][i as usize % 5];
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0 + i as f32 * 0.37, 32.0 - i as f32 * 0.21));
        // Sprites behind, level with and in front of the particles of layer 100, and one
        // between the layers. A particle level with a sprite is drawn over it.
        f.sprite(block, Vec2::new(26.0, 18.0)).layer(100).order(127);
        f.sprite(block, Vec2::new(40.0, 18.0)).layer(100).order(128);
        f.sprite(block, Vec2::new(26.0, 30.0)).layer(100).order(129);
        f.sprite(block, Vec2::new(44.0, 28.0)).layer(130);
        h.render();
        let mut picture = h.renderer.read_final().2;
        for view in BufferView::ALL {
            picture.extend(h.renderer.read_buffer(view).2);
        }
        run.pictures.push(picture);
        let bits = |p: &ParticleState| [p.pos.x, p.pos.y, p.vel.x, p.vel.y, p.life, p.kind as f32].map(f32::to_bits);
        run.particles.push(h.renderer.read_particles().iter().filter(|p| p.kind != CROWD).map(bits).collect());
        run.splatted.push(h.renderer.particles.splatted());
    }
    run
}

#[test]
fn splatted_points_leave_the_picture_the_point_draw_leaves() {
    let (points, splat) = (frames(false), frames(true));
    assert!(points.splatted.iter().all(|&s| !s), "few particles are drawn as points");
    let crowded: Vec<bool> = (0..FRAMES).map(|i| !(15..24).contains(&i)).collect();
    assert_eq!(splat.splatted, crowded, "many particles are splatted, while the crowd lives");
    assert!(points.pictures.iter().zip(&points.pictures[1..]).any(|(a, b)| a != b), "the scene moves");
    for i in 0..FRAMES as usize {
        let differ = points.pictures[i].iter().zip(&splat.pictures[i]).filter(|(x, y)| x != y).count();
        assert_eq!(differ, 0, "frame {i}: {differ} bytes differ");
        assert!(!points.particles[i].is_empty(), "frame {i}: particles are alive");
        assert!(points.particles[i] == splat.particles[i], "frame {i}: the particles differ");
    }
}
