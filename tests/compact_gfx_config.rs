//! Compact single-screen `GfxConfig::compact()` preset and tight staging-buffer caps.

use voidlith::gfx::translucent::Blend;
use voidlith::headless::Headless;
use voidlith::prelude::*;

#[test]
fn compact_preset_sets_single_screen_capacities_below_stress_defaults() {
    let compact = GfxConfig::compact();
    let default = GfxConfig::default();

    // Stress benchmark defaults remain unchanged.
    assert_eq!(default.max_sprites, 262_144);
    assert_eq!(default.max_particles, 262_144);
    assert_eq!(default.max_streaks, 16_384);
    assert_eq!(default.max_prim_verts, 65_536);
    assert_eq!(default.max_prim_indices, 196_608);
    assert_eq!(default.max_fx, 16_384);
    assert_eq!(default.max_lights, 1_024);
    assert_eq!(default.max_translucent, 16_384);
    assert_eq!(default.max_material_sprites, 16_384);
    assert_eq!(default.max_sprite_ids, 16_384);
    assert_eq!(default.max_paint_chunks, 64);
    assert_eq!(default.atlas_pages, 2);

    // Compact preset matches the single-screen capacities.
    assert_eq!(compact.virtual_size, (320, 180));
    assert_eq!(compact.guard, 32);
    assert_eq!(compact.atlas_page_size, 2_048);
    assert_eq!(compact.atlas_pages, 1);
    assert_eq!(compact.max_sprites, 2_048);
    assert_eq!(compact.max_overlay, 2_048);
    assert_eq!(compact.max_debug, 1_024);
    assert_eq!(compact.max_distort_sprites, 128);
    assert_eq!(compact.max_translucent, 1_024);
    assert_eq!(compact.max_material_sprites, 256);
    assert_eq!(compact.max_fx, 1_024);
    assert_eq!(compact.max_lights, 64);
    assert_eq!(compact.max_sprite_ids, 1_024);
    assert_eq!(compact.max_particles, 4_096);
    assert_eq!(compact.max_streaks, 0);
    assert_eq!(compact.max_paint_chunks, 16);
    assert_eq!(compact.max_paint_stamps, 512);
    assert_eq!(compact.max_prim_verts, 4_096);
    assert_eq!(compact.max_prim_indices, 12_288);
}

#[test]
fn renderer_with_compact_config_enforces_tight_capacities_and_renders() {
    let mut cfg = GfxConfig::compact();
    cfg.virtual_size = (160, 90);
    cfg.max_distort_sprites = 0;

    let mut h = Headless::new(cfg.clone(), 1).expect("compact GfxConfig boots cleanly");
    assert_eq!(h.renderer.particles.capacity(), cfg.max_particles);
    assert_eq!(h.renderer.particles.streak_capacity(), 0);
    assert_eq!(h.renderer.cfg.max_sprites, 2_048);
    assert_eq!(h.renderer.cfg.max_lights, 64);
    assert_eq!(h.renderer.cfg.max_material_sprites, 256);

    // Normal single-screen frame within compact limits renders with zero drops.
    {
        let mut frame = h.renderer.begin_frame();
        frame.sprite(Sprite::WHITE, Vec2::new(10.0, 10.0)).scale(8.0, 8.0);
        frame.sprite(Sprite::WHITE, Vec2::new(20.0, 10.0)).scale(8.0, 8.0).translucent(Blend::Alpha).opacity(0.5);
        frame.rect(Vec2::new(4.0, 4.0), Vec2::new(12.0, 12.0), Color::hex(0xffaa33));
        frame.light(Light::point(Vec2::new(16.0, 16.0), 48.0).color(Color::WHITE).intensity(1.0));
        frame.ui_text(Vec2::new(2.0, 2.0), "COMPACT", Color::WHITE);
    }
    h.render();
    assert_eq!(h.renderer.dropped(), 0);

    // Exceeding the compact sprite and light caps drops at the tight limits (2,048 sprites, 64 lights),
    // proving staging buffers reflect the compact capacities rather than 262k/1024 stress defaults.
    {
        let mut frame = h.renderer.begin_frame();
        for i in 0..(cfg.max_sprites + 3) {
            frame.sprite(Sprite::WHITE, Vec2::new((i % 64) as f32, (i / 64) as f32));
        }
        for i in 0..(cfg.max_lights + 2) {
            frame.light(Light::point(Vec2::new(i as f32, 0.0), 16.0));
        }
    }
    h.render();
    assert_eq!(h.renderer.dropped(), 5, "3 excess sprites + 2 excess lights must be dropped at compact limits");
}
