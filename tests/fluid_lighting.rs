//! Lit and GI-coupled fluid dye and `BufferView::Fluid`.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::{BufferView, Gi};
use voidlith::gfx::fluid::{FluidLook, FluidSettings};

const W: u32 = 96;
const H: u32 = 64;

fn cfg() -> GfxConfig {
    GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() }
}

fn solid(h: &mut Headless, w: u32, hgt: u32, rgb: [u8; 3]) -> Sprite {
    let px: Vec<u8> = (0..w * hgt).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    h.renderer.add_sprite(w, hgt, &px, None, (0, 0)).unwrap()
}

fn rgb(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn luma(c: [u8; 3]) -> u32 {
    c[0] as u32 + c[1] as u32 + c[2] as u32
}

#[test]
fn cold_smoke_is_lit_by_scene_lights_and_hot_fire_stays_self_lit() {
    let run = |lit: bool, with_light: bool, dye: [f32; 4], look_fn: fn() -> FluidLook| {
        let mut h = Headless::new(cfg(), 1).unwrap();
        let bg = solid(&mut h, W, H, [20, 20, 24]);
        let mut look = look_fn();
        look.lit = lit;
        h.renderer.settings.lighting = true;
        h.renderer.settings.ambient = Color::linear(0.05, 0.05, 0.05);
        h.renderer.settings.fluid = Some(FluidSettings { look, ..Default::default() });
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bg, Vec2::ZERO).layer(0);
        if with_light {
            f.light(Light::point(Vec2::new(48.0, 32.0), 40.0).color(Color::linear(2.0, 1.5, 1.0)).intensity(2.0));
        }
        f.fluid_emit(Vec2::new(48.0, 32.0), dye, 10.0);
        drop(f);
        h.render();
        rgb(&h.renderer.read_final(), 48, 32)
    };

    let dark_smoke = run(true, false, [1.0, 0.0, 0.0, 0.0], FluidLook::smoke);
    let bright_smoke = run(true, true, [1.0, 0.0, 0.0, 0.0], FluidLook::smoke);
    let unlit_smoke = run(false, false, [1.0, 0.0, 0.0, 0.0], FluidLook::smoke);
    assert!(luma(bright_smoke) > luma(dark_smoke) * 3, "lit smoke should brighten under light: bright={bright_smoke:?}, dark={dark_smoke:?}");
    assert!(luma(unlit_smoke) > luma(dark_smoke) * 2, "unlit smoke should ignore dark ambient: unlit={unlit_smoke:?}, dark={dark_smoke:?}");

    // Hot fire stays bright even in near-zero ambient light.
    let dark_fire = run(true, false, [1.0, 1.0, 0.0, 0.0], FluidLook::fire);
    let [r, g, b] = dark_fire.map(u32::from);
    assert!(luma(dark_fire) > 300 && r >= g && g > b + 20, "hot fire should remain bright and warm in the dark: {dark_fire:?}");
}

#[test]
fn hot_fluid_dye_illuminates_nearby_walls_via_gi_and_smoke_occlude_blocks_gi() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    let wall = solid(&mut h, W, H, [180, 180, 180]);
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::BLACK;
    h.renderer.settings.gi = Gi::radiance_cascades();

    // Baseline with no fluid: zero GI.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.sprite(wall, Vec2::ZERO).layer(0);
    }
    h.render();
    let bare_gi = rgb(&h.renderer.read_buffer(BufferView::Gi), 68, 32);
    assert_eq!(bare_gi, [0, 0, 0], "no fluid and no lights should give black GI");

    // Hot fire dye at (40, 32) lights up the unlit wall pixel at (62, 32) through GI.
    h.renderer.settings.fluid = Some(FluidSettings { look: FluidLook::fire(), ..Default::default() });
    for _ in 0..2 {
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.sprite(wall, Vec2::ZERO).layer(0);
        f.fluid_emit(Vec2::new(40.0, 32.0), [1.2, 1.0, 0.0, 0.0], 8.0);
        drop(f);
        h.render();
    }
    let fire_gi = rgb(&h.renderer.read_buffer(BufferView::Gi), 62, 32);
    assert!(luma(fire_gi) > 40 && fire_gi[0] > fire_gi[2], "hot fluid should light nearby wall warmly via GI: {fire_gi:?}");

    // Dense cold smoke wall between an emissive sprite at x=20 and probe at x=76:
    // with smoke_occlude = 0.0 (default) GI passes through; with smoke_occlude = 0.5 it is blocked.
    let emitter = solid(&mut h, 8, 24, [255, 220, 180]);
    let measure_behind_smoke = |smoke_occlude: f32| {
        let mut h = Headless::new(cfg(), 1).unwrap();
        let bg = solid(&mut h, W, H, [180, 180, 180]);
        let em = solid(&mut h, 8, 24, [255, 220, 180]);
        let mut look = FluidLook::smoke();
        look.smoke_occlude = smoke_occlude;
        h.renderer.settings.lighting = true;
        h.renderer.settings.ambient = Color::BLACK;
        h.renderer.settings.gi = Gi::radiance_cascades();
        h.renderer.settings.fluid = Some(FluidSettings { look, ..Default::default() });
        for _ in 0..2 {
            h.renderer.sim_steps = 1;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            f.sprite(bg, Vec2::ZERO).layer(0);
            f.sprite(em, Vec2::new(16.0, 20.0)).layer(1).emissive(1.0);
            // Vertical smoke curtain at x=44.
            for y in [16.0, 32.0, 48.0] {
                f.fluid_emit(Vec2::new(44.0, y), [2.0, 0.0, 0.0, 0.0], 12.0);
            }
            drop(f);
            h.render();
        }
        rgb(&h.renderer.read_buffer(BufferView::Gi), 72, 32)
    };
    let _ = emitter;
    let pass_through = measure_behind_smoke(0.0);
    let occluded = measure_behind_smoke(0.5);
    assert!(luma(pass_through) > 30, "default smoke_occlude=0 should let GI pass: {pass_through:?}");
    assert!(luma(occluded) * 2 < luma(pass_through), "smoke_occlude=0.5 should strongly attenuate GI behind dense smoke: occluded={occluded:?}, open={pass_through:?}");
}

#[test]
fn fluid_buffer_view_is_black_when_off_and_shows_dye_when_active() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
    }
    h.render();
    let off = h.renderer.read_buffer(BufferView::Fluid);
    assert!(off.2.chunks_exact(4).all(|p| p[..3] == [0, 0, 0]), "Fluid view should be black while fluid is off");

    h.renderer.settings.fluid = Some(FluidSettings { look: FluidLook::fire(), ..Default::default() });
    h.renderer.sim_steps = 1;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.fluid_emit(Vec2::new(30.0, 32.0), [1.0, 0.0, 0.0, 0.0], 8.0);
        f.fluid_emit(Vec2::new(66.0, 32.0), [1.0, 1.0, 0.0, 0.0], 8.0);
    }
    h.render();
    let on = h.renderer.read_buffer(BufferView::Fluid);
    let cold_px = rgb(&on, 30, 32);
    let hot_px = rgb(&on, 66, 32);
    let empty_px = rgb(&on, 4, 4);
    assert_eq!(empty_px, [0, 0, 0], "empty cell should be black");
    assert!(cold_px[2] > cold_px[0] && luma(cold_px) > 40, "cold dye should look cool cyan/blue: {cold_px:?}");
    assert!(hot_px[0] > hot_px[2] && luma(hot_px) > 100, "hot dye should look warm orange/yellow: {hot_px:?}");
}
