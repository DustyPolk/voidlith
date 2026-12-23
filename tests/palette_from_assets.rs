//! Automatic palette extraction from loaded sprite-atlas art (`Palette::FromAssets`).

use voidlith::headless::Headless;
use voidlith::prelude::*;
use std::collections::HashSet;

const W: u32 = 64;
const H: u32 = 36;

fn small() -> GfxConfig {
    GfxConfig {
        virtual_size: (W, H),
        guard: 8,
        max_sprites: 128,
        max_particles: 64,
        ..Default::default()
    }
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn palette_rgbs(pal: &Palette) -> Vec<[u8; 3]> {
    pal.colors.iter().map(|c| c.to_rgb8()).collect()
}

#[test]
fn empty_assets_and_builtin_sprites_error_and_exclude_small_font() {
    let mut h = Headless::new(small(), 1).unwrap();

    // Fresh renderer has built-in WHITE, MISSING checker, and 3x5 font — none may count as user assets.
    assert!(h.renderer.palette_from_assets(256).is_err());
    assert!(Palette::from_assets(&h.renderer, 256).is_err());
    assert!(h.renderer.set_palette_from_assets(256).is_err());
    assert!(h.renderer.palette().is_none());

    // Lazily uploading the built-in proportional small_font must also stay excluded.
    let _ = h.renderer.small_font();
    assert!(h.renderer.palette_from_assets(256).is_err());

    // Adding a single user colour yields only that colour (no built-in white or magenta).
    let _s = h.renderer.add_sprite(1, 1, &[40, 120, 200, 255], None, (0, 0)).unwrap();
    let pal = h.renderer.palette_from_assets(256).unwrap();
    assert_eq!(palette_rgbs(&pal), vec![[40, 120, 200]]);
    assert_eq!(Palette::from_assets(&h.renderer, 256).unwrap(), pal);

    // Triggering small_font AFTER a user sprite is added & freed (reusing a freed id) still stays excluded.
    let mut h2 = Headless::new(small(), 1).unwrap();
    let temp = h2.renderer.add_sprite(1, 1, &[12, 34, 56, 255], None, (0, 0)).unwrap();
    assert!(h2.renderer.free_sprite(temp));
    let _ = h2.renderer.small_font();
    assert!(h2.renderer.palette_from_assets(256).is_err());
    let _red = h2.renderer.add_sprite(1, 1, &[210, 30, 40, 255], None, (0, 0)).unwrap();
    assert_eq!(palette_rgbs(&h2.renderer.palette_from_assets(256).unwrap()), vec![[210, 30, 40]]);
}

#[test]
fn add_replace_and_free_update_asset_palette_incrementally() {
    let mut h = Headless::new(small(), 1).unwrap();

    // Sprite A: two opaque pixels (alpha 255 and alpha 128) and two transparent pixels (alpha 127 and 0).
    let rgba_a = [
        10, 20, 30, 255, // opaque
        200, 50, 60, 128, // opaque (threshold inclusive)
        99, 99, 99, 127, // transparent (excluded)
        123, 234, 45, 0, // transparent (excluded)
    ];
    let a = h.renderer.add_sprite(2, 2, &rgba_a, None, (0, 0)).unwrap();
    assert_eq!(palette_rgbs(&h.renderer.palette_from_assets(256).unwrap()), vec![[10, 20, 30], [200, 50, 60]]);

    // Sprite B shares [10, 20, 30] and introduces [50, 180, 90].
    let rgba_b = [10, 20, 30, 255, 50, 180, 90, 255];
    let b = h.renderer.add_sprite(2, 1, &rgba_b, None, (0, 0)).unwrap();
    assert_eq!(palette_rgbs(&h.renderer.palette_from_assets(256).unwrap()), vec![[10, 20, 30], [50, 180, 90], [200, 50, 60]]);

    // Replace A with [240, 220, 100]: drops [200, 50, 60] while [10, 20, 30] stays via B.
    h.renderer.replace_sprite(a, 1, 1, &[240, 220, 100, 255], None, (0, 0)).unwrap();
    assert_eq!(palette_rgbs(&h.renderer.palette_from_assets(256).unwrap()), vec![[10, 20, 30], [50, 180, 90], [240, 220, 100]]);

    // Add fully transparent sprite C, then replace it with an opaque colour.
    let c = h.renderer.add_sprite(1, 1, &[255, 0, 0, 0], None, (0, 0)).unwrap();
    assert_eq!(palette_rgbs(&h.renderer.palette_from_assets(256).unwrap()), vec![[10, 20, 30], [50, 180, 90], [240, 220, 100]]);
    h.renderer.replace_sprite(c, 1, 1, &[77, 88, 99, 255], None, (0, 0)).unwrap();
    assert_eq!(
        palette_rgbs(&h.renderer.palette_from_assets(256).unwrap()),
        vec![[10, 20, 30], [50, 180, 90], [77, 88, 99], [240, 220, 100]]
    );

    // Freeing removes colours whose reference count drops to zero.
    assert!(h.renderer.free_sprite(a));
    assert_eq!(palette_rgbs(&h.renderer.palette_from_assets(256).unwrap()), vec![[10, 20, 30], [50, 180, 90], [77, 88, 99]]);
    assert!(h.renderer.free_sprite(b));
    assert_eq!(palette_rgbs(&h.renderer.palette_from_assets(256).unwrap()), vec![[77, 88, 99]]);
    assert!(h.renderer.free_sprite(c));
    assert!(h.renderer.palette_from_assets(256).is_err());
}

#[test]
fn set_palette_from_assets_quantizes_small_art_bit_identically() {
    let mut h = Headless::new(small(), 1).unwrap();

    // 16 distinct hand-picked colours in a 16x16 sprite (each 4x4 block is one colour), plus a backdrop.
    let swatches: [[u8; 3]; 16] = [
        [24, 20, 37],
        [38, 43, 68],
        [58, 68, 102],
        [90, 105, 136],
        [139, 155, 180],
        [192, 203, 220],
        [255, 255, 255],
        [255, 0, 68],
        [104, 56, 108],
        [181, 80, 136],
        [246, 117, 122],
        [232, 183, 150],
        [194, 133, 105],
        [62, 137, 72],
        [99, 199, 77],
        [254, 231, 97],
    ];
    let mut sprite_rgba = vec![0u8; 16 * 16 * 4];
    for y in 0..16u32 {
        for x in 0..16u32 {
            let rgb = swatches[((y / 4) * 4 + (x / 4)) as usize];
            let i = ((y * 16 + x) * 4) as usize;
            sprite_rgba[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    let backdrop_rgb = [12, 14, 22];
    let backdrop_rgba: Vec<u8> = (0..(W + 16) * (H + 16)).flat_map(|_| [backdrop_rgb[0], backdrop_rgb[1], backdrop_rgb[2], 255]).collect();

    let bg = h.renderer.add_sprite(W + 16, H + 16, &backdrop_rgba, None, (0, 0)).unwrap();
    let hero = h.renderer.add_sprite(16, 16, &sprite_rgba, None, (0, 0)).unwrap();

    h.renderer.set_palette_from_assets(256).unwrap();
    assert_eq!(h.renderer.palette().unwrap().colors.len(), 17);

    // Draw unlit with default dithering enabled: every exact palette colour must pass through bit-identically.
    h.renderer.settings.lighting = false;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    f.sprite(bg, Vec2::new(-8.0, -8.0)).layer(0).unlit();
    f.sprite(hero, Vec2::new(24.0, 10.0)).layer(1).unlit();
    h.render();

    let img = h.renderer.read_final();
    for y in 0..16u32 {
        for x in 0..16u32 {
            let expected = swatches[((y / 4) * 4 + (x / 4)) as usize];
            let actual = px(&img, 24 + x, 10 + y);
            assert_eq!(actual, expected, "mismatch at sprite pixel ({x}, {y})");
        }
    }
    assert_eq!(px(&img, 2, 2), backdrop_rgb);
}

#[test]
fn set_palette_from_assets_reduces_over_256_colors_cleanly() {
    let mut h = Headless::new(small(), 1).unwrap();

    // 32x32 sprite with 1024 distinct sRGB colours (> 256).
    let mut rgba = vec![0u8; 32 * 32 * 4];
    for y in 0..32u32 {
        for x in 0..32u32 {
            let r = (x * 8) as u8;
            let g = (y * 8) as u8;
            let b = (((x + y) * 4) % 256) as u8;
            let i = ((y * 32 + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&[r, g, b, 255]);
        }
    }
    let big = h.renderer.add_sprite(32, 32, &rgba, None, (0, 0)).unwrap();

    // Clamps above 256 cleanly.
    let capped = h.renderer.palette_from_assets(512).unwrap();
    assert_eq!(capped.colors.len(), 256);

    // Reduces deterministically to 32 colours and derives ramps.
    h.renderer.set_palette_from_assets(32).unwrap();
    let pal = h.renderer.palette().unwrap().clone();
    assert_eq!(pal.colors.len(), 32);
    assert_eq!(h.renderer.palette_from_assets(32).unwrap(), pal);
    assert!(!pal.ramps().is_empty(), "expected automatically derived lighting ramps");

    // Render lit scene and verify every output pixel belongs strictly to the extracted palette.
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.35, 0.35, 0.4);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    f.sprite(big, Vec2::new(16.0, 2.0)).layer(1);
    f.light(Light::point(Vec2::new(32.0, 18.0), 48.0).color(Color::rgb8(255, 220, 180)));
    h.render();

    let img = h.renderer.read_final();
    let allowed: HashSet<[u8; 3]> = pal.colors.iter().map(|c| c.to_rgb8()).collect();
    let stray: HashSet<[u8; 3]> = img.2.as_chunks::<4>().0.iter().map(|p| [p[0], p[1], p[2]]).filter(|p| !allowed.contains(p)).collect();
    assert!(stray.is_empty(), "off-palette pixels rendered: {stray:?}");
}
