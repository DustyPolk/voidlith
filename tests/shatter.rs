//! Shattering a sprite into particles and assembling it again (SPEC.md section 11.3).
//! These render for real and need a GPU adapter (a software one is fine).

use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::gfx::particles::{Impulse, ParticleKind, Shatter};

type Image = (u32, u32, Vec<u8>);

fn small() -> GfxConfig {
    GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 4096, ..Default::default() }
}

fn px(img: &Image, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

/// Pixels that are not black, as (x, y).
fn drawn(img: &Image) -> Vec<(u32, u32)> {
    (0..img.1).flat_map(|y| (0..img.0).map(move |x| (x, y))).filter(|&(x, y)| px(img, x, y) != [0, 0, 0]).collect()
}

/// A 12x10 sprite with holes in it and a different colour on every texel, so that a piece in
/// the wrong place or the wrong colour shows. Returns it with the number of its opaque texels.
fn patchwork(h: &mut Headless) -> (Sprite, u32) {
    let (w, hgt) = (12u32, 10u32);
    let mut rgba = Vec::new();
    let mut opaque = 0;
    for y in 0..hgt {
        for x in 0..w {
            // Round the corners and punch a hole, so the shape is not its rectangle.
            let corner = (x < 2 || x >= w - 2) && (y < 2 || y >= hgt - 2);
            let hole = (4..7).contains(&x) && (3..6).contains(&y);
            let alpha = if corner || hole { 0 } else { 255 };
            opaque += (alpha == 255) as u32;
            rgba.extend_from_slice(&[60 + x as u8 * 16, 60 + y as u8 * 18, 200 - x as u8 * 9, alpha]);
        }
    }
    (h.renderer.sprite_from_rgba(w, hgt, &rgba, (6, 9)), opaque)
}

/// Renders one frame in which one tick passes. `draw` records what the game would draw.
fn frame(h: &mut Headless, draw: impl FnOnce(&mut Frame)) -> Image {
    h.renderer.sim_steps = 1;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    draw(&mut f);
    h.render();
    h.renderer.read_final()
}

/// Pieces that float: no gravity, no drag, no collisions, and they do not fade.
fn floating() -> ParticleKind {
    ParticleKind { gravity: 0.0, drag: 0.0, collide: false, fade_ticks: 0.0, ..Default::default() }
}

#[test]
fn a_shattered_sprite_becomes_one_particle_per_opaque_texel() {
    let mut h = Headless::new(small(), 1).unwrap();
    let (sprite, opaque) = patchwork(&mut h);
    h.renderer.particles.set_kind(1, floating());
    let pos = Vec2::new(30.0, 22.0);
    for flip in [false, true] {
        let whole = frame(&mut h, |f| {
            f.sprite(sprite, pos).flip_x(flip);
        });
        assert_eq!(drawn(&whole).len() as u32, opaque);

        // A slow wind: every piece waits a few ticks before it leaves. Until then the pieces
        // are the sprite, texel for texel, so the picture is the same without drawing it.
        let wind = Impulse::BlowAway { wind: Vec2::new(0.25, 0.0) };
        let pieces = h.renderer.shatter(Shatter::sprite(sprite, pos).impulse(wind).kind(1).life(60.0).flip_x(flip));
        assert_eq!(pieces, opaque, "one piece per opaque texel");
        let after = frame(&mut h, |_| {});
        assert_eq!(after.2, whole.2, "flip {flip}: the pieces are not where the sprite was, or not its colours");

        // Then they leave, and in the end they are gone.
        let mut later = after;
        for _ in 0..60 {
            later = frame(&mut h, |_| {});
        }
        assert_ne!(later.2, whole.2);
        for _ in 0..120 {
            later = frame(&mut h, |_| {});
        }
        assert!(drawn(&later).is_empty(), "pieces outlived their life");
    }

    // What cannot be shattered returns 0 and spawns nothing: a 17th sprite in one frame.
    let mut counts = Vec::new();
    for _ in 0..17 {
        counts.push(h.renderer.shatter(Shatter::sprite(sprite, pos).kind(1)));
    }
    assert!(counts[..16].iter().all(|&n| n == opaque) && counts[16] == 0, "{counts:?}");
}

#[test]
fn pieces_bounce_off_solids_and_are_lit() {
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.0, 0.0, 0.0);
    // A grey floor across the bottom of the view and a magenta block above it.
    let floor = h.renderer.sprite_from_rgba(64, 8, &[120, 120, 120, 255].repeat(64 * 8), (0, 0));
    let block = h.renderer.sprite_from_rgba(8, 8, &[255, 0, 255, 255].repeat(64), (0, 0));
    let scene = |f: &mut Frame, light: bool| {
        f.sprite(floor, Vec2::new(0.0, 28.0)).casts_shadow();
        if light {
            f.light(Light::point(Vec2::new(32.0, 14.0), 60.0).intensity(2.0));
        }
    };
    let magenta = |img: &Image| -> Vec<(u32, u32)> { drawn(img).into_iter().filter(|&(x, y)| px(img, x, y)[0] > px(img, x, y)[1] + 40).collect() };

    frame(&mut h, |f| scene(f, true));
    // Pieces that fall, collide and bounce well. The block lets go all at once and drops.
    h.renderer.particles.set_kind(3, ParticleKind { bounce: 0.8, ..Default::default() });
    let drop = Impulse::Crumble { row_delay: 0.0 };
    assert_eq!(h.renderer.shatter(Shatter::sprite(block, Vec2::new(28.0, 8.0)).impulse(drop).kind(3).life(2000.0)), 64);
    let mut mean_y = Vec::new();
    let mut img = frame(&mut h, |f| scene(f, true));
    for tick in 0..300 {
        img = frame(&mut h, |f| scene(f, true));
        let pieces = magenta(&img);
        assert!(pieces.iter().all(|&(_, y)| y < 28), "tick {tick}: a piece is inside the floor");
        mean_y.push(pieces.iter().map(|p| p.1 as f32).sum::<f32>() / pieces.len().max(1) as f32);
    }
    // They came down to the floor, went back up, and in the end lie on it.
    let landed = mean_y.iter().position(|&y| y > 24.5).expect("the pieces never reached the floor");
    assert!(mean_y[landed..].iter().any(|&y| y < 22.0), "nothing bounced: {:?}", &mean_y[..60]);
    let resting = magenta(&img);
    assert!(!resting.is_empty() && resting.iter().all(|&(_, y)| y >= 24), "pieces should rest on the floor: {resting:?}");

    // Lit like everything else: without the light the pieces are black, with it they show.
    let dark = frame(&mut h, |f| scene(f, false));
    assert!(magenta(&dark).is_empty());
    assert!(!magenta(&frame(&mut h, |f| scene(f, true))).is_empty());
}

#[test]
fn assembling_is_shattering_run_backwards() {
    const TICKS: usize = 30;
    let kind = ParticleKind { gravity: 0.05, drag: 0.02, collide: false, fade_ticks: 0.0, ..Default::default() };
    let pos = Vec2::new(32.0, 16.0);
    let what = |sprite| Shatter::sprite(sprite, pos).impulse(Impulse::Explode { origin: Vec2::new(1.0, 2.0), speed: 1.2 }).kind(2).life(400.0).seed(7);

    // Forwards: the picture after every tick.
    let mut h = Headless::new(small(), 1).unwrap();
    let (sprite, opaque) = patchwork(&mut h);
    h.renderer.particles.set_kind(2, kind);
    let whole = frame(&mut h, |f| {
        f.sprite(sprite, pos);
    });
    h.renderer.shatter(what(sprite));
    let forwards: Vec<Image> = (0..TICKS).map(|_| frame(&mut h, |_| {})).collect();

    // Backwards, in a fresh renderer.
    let mut h = Headless::new(small(), 1).unwrap();
    let (sprite, _) = patchwork(&mut h);
    h.renderer.particles.set_kind(2, kind);
    assert_eq!(h.renderer.assemble(what(sprite), TICKS as u32), opaque);
    let backwards: Vec<Image> = (0..TICKS + 1).map(|_| frame(&mut h, |_| {})).collect();

    // After k ticks of assembling, the pieces are where they were TICKS - k ticks into the
    // shatter. A piece that sits on the edge between two pixels may round the other way.
    for k in 1..TICKS {
        let (a, b) = (&backwards[k - 1], &forwards[TICKS - k - 1]);
        let differing = (0..a.0 * a.1).filter(|&i| a.2[i as usize * 4..][..3] != b.2[i as usize * 4..][..3]).count();
        assert!(differing <= 4, "tick {k}: {differing} pixels differ from the shatter run backwards");
    }
    // The pieces were spread out at the start, and at the end they are the sprite, exactly.
    assert!(drawn(&backwards[0]).len() > drawn(&whole).len() / 2 && backwards[0].2 != whole.2);
    assert_eq!(backwards[TICKS - 1].2, whole.2, "after {TICKS} ticks the sprite is whole");
    // One tick later the pieces are gone: from here on the game draws the sprite itself.
    assert!(drawn(&backwards[TICKS]).is_empty());
}

#[test]
fn each_impulse_moves_the_pieces_its_own_way() {
    // A white 16x16 block in the middle of the view: texels at x 24..40, y 10..26.
    let run = |impulse: Impulse, ticks: usize| -> Image {
        let mut h = Headless::new(small(), 1).unwrap();
        h.renderer.particles.set_kind(1, floating());
        let block = h.renderer.sprite_from_rgba(16, 16, &[255; 16 * 16 * 4], (0, 0));
        h.renderer.shatter(Shatter::sprite(block, Vec2::new(24.0, 10.0)).impulse(impulse).kind(1).life(600.0));
        let mut img = frame(&mut h, |_| {});
        for _ in 1..ticks {
            img = frame(&mut h, |_| {});
        }
        if std::env::var("VOIDLITH_SHOTS").is_ok() {
            std::fs::create_dir_all("target/shots/09-shatter").unwrap();
            let name = format!("{impulse:?}").split([' ', '{']).next().unwrap().to_lowercase();
            save_png(format!("target/shots/09-shatter/impulse_{name}_{ticks}.png"), img.0, img.1, &img.2).unwrap();
        }
        img
    };
    let mean_x = |pts: &[(u32, u32)]| pts.iter().map(|p| p.0 as f32).sum::<f32>() / pts.len().max(1) as f32;
    let (left, right, top, bottom) = (24, 39, 10, 25);

    // Explode: outwards on every side.
    let img = run(Impulse::Explode { origin: Vec2::ZERO, speed: 1.5 }, 8);
    let pts = drawn(&img);
    assert!(pts.iter().any(|p| p.0 < left) && pts.iter().any(|p| p.0 > right) && pts.iter().any(|p| p.1 < top) && pts.iter().any(|p| p.1 > bottom));

    // Slice along x: the half below the cut goes right, the half above it left, each still nearly in one piece.
    let img = run(Impulse::Slice { dir: Vec2::X, speed: 1.0 }, 5);
    let pts = drawn(&img);
    let (upper, lower): (Vec<_>, Vec<_>) = pts.iter().partition(|p| p.1 < 18);
    assert!(mean_x(&upper) < 28.0 && mean_x(&lower) > 35.0, "upper {} lower {}", mean_x(&upper), mean_x(&lower));
    assert!(pts.len() > 240, "the halves broke up: only {} of 256 pixels left", pts.len());

    // Crumble: the bottom rows have left while the top row has not moved.
    let img = run(Impulse::Crumble { row_delay: 3.0 }, 12);
    assert!((left..=right).all(|x| px(&img, x, top) == [255, 255, 255]), "the top row should still be whole");
    assert!((left..=right).any(|x| px(&img, x, bottom) != [255, 255, 255]), "the bottom row should have started to go");

    // Blow away with a wind to the right: the downwind edge goes first, the upwind edge last.
    let wind = Impulse::BlowAway { wind: Vec2::new(1.0, 0.0) };
    let img = run(wind, 14);
    let pts = drawn(&img);
    assert!((top..=bottom).all(|y| px(&img, left, y) == [255, 255, 255]), "the upwind edge should still be whole");
    assert!(pts.iter().any(|p| p.0 > right + 3), "nothing was carried downwind");
    assert!(pts.iter().all(|p| p.0 >= left), "pieces went against the wind");
    let img = run(wind, 60);
    assert!((top..=bottom).all(|y| px(&img, left, y) != [255, 255, 255]), "the upwind edge should have gone by now");
}
