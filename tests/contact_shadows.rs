//! Depth-tested, sky-clipped Contact Shadows integration tests.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::LayerCfg;
use voidlith::gfx::batch::StaticBatch;
use voidlith::gfx::contact_shadow::MAX_CONTACT_SHADOWS;
use voidlith::gfx::translucent::Blend;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    static HOT_RELOAD_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

const W: u32 = 80;
const H: u32 = 64;

fn cfg() -> GfxConfig {
    GfxConfig {
        virtual_size: (W, H),
        guard: 8,
        max_sprites: 512,
        max_particles: 64,
        ..Default::default()
    }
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
fn contact_shadow_darkens_floor_lit_and_unlit_snaps_to_palette_skips_when_empty_and_counts_overflow() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.gpu_timings = true;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;

    // Timer row ordering: trails < contact shadows < translucent.
    let names: Vec<&str> = h.renderer.gpu_times.passes().iter().map(|p| p.name).collect();
    let trails_idx = names.iter().position(|&n| n == "trails").expect("trails timer row");
    let cs_idx = names.iter().position(|&n| n == "contact shadows").expect("contact shadows timer row");
    let trans_idx = names.iter().position(|&n| n == "translucent").expect("translucent timer row");
    assert!(trails_idx < cs_idx && cs_idx < trans_idx, "expected trails < contact shadows < translucent, got {names:?}");

    let floor = solid(&mut h, W, H, [200, 180, 160]);

    // 1. Inactive frame: 0.000 ms for "contact shadows" and baseline output.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        assert_eq!(f.contact_shadow_count(), 0);
    }
    h.render();
    let baseline = h.renderer.read_final();
    h.renderer.flush_gpu_times();
    assert_eq!(h.renderer.gpu_times.passes()[cs_idx].mean_ms, 0.0, "inactive contact shadows pass must report 0.000 ms");

    // 2. Active contact shadow with lighting = false darkens center, leaves outside untouched.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        f.contact_shadow(Vec2::new(40.0, 32.0), Vec2::new(10.0, 5.0)).strength(0.6).softness(0.5).layer(5);
        assert_eq!(f.contact_shadow_count(), 1);
    }
    h.render();
    let unlit_img = h.renderer.read_final();
    let center = rgb(&unlit_img, 40, 32);
    let outside = rgb(&unlit_img, 10, 10);
    assert!(
        luma(center) + 80 < luma(outside),
        "unlit contact shadow must darken floor at center: center={center:?} outside={outside:?}"
    );
    assert_eq!(outside, rgb(&baseline, 10, 10), "floor outside shadow ellipse must stay untouched");

    // 3. Active contact shadow with lighting = true + active palette snaps strictly to palette.
    let palette_hex = [0x141013, 0x3b2c35, 0x735751, 0xa78a7f, 0xd9c2b2, 0xf5efe6];
    let allowed: Vec<[u8; 3]> = palette_hex.iter().map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]).collect();
    h.renderer.set_palette(Some(Palette::from_hex(&palette_hex)));
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.6, 0.6, 0.6);

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        f.light(Light::point(Vec2::new(40.0, 32.0), 60.0).color(Color::WHITE).intensity(0.8));
    }
    h.render();
    let lit_base = h.renderer.read_final();

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        f.light(Light::point(Vec2::new(40.0, 32.0), 60.0).color(Color::WHITE).intensity(0.8));
        f.contact_shadow(Vec2::new(40.0, 32.0), Vec2::new(10.0, 5.0)).strength(0.65).softness(0.5).layer(5);
    }
    h.render();
    let lit_img = h.renderer.read_final();
    assert!(
        luma(rgb(&lit_img, 40, 32)) + 40 < luma(rgb(&lit_base, 40, 32)),
        "lit contact shadow must darken floor: shadowed={:?} baseline={:?}",
        rgb(&lit_img, 40, 32),
        rgb(&lit_base, 40, 32)
    );
    for y in 0..H {
        for x in 0..W {
            let px = rgb(&lit_img, x, y);
            assert!(allowed.contains(&px), "off-palette pixel {px:?} at ({x}, {y})");
        }
    }

    // 4. Subsequent inactive frame is bit-identical to baseline and reports 0.000 ms.
    h.renderer.flush_gpu_times();
    h.renderer.set_palette(None);
    h.renderer.settings.lighting = false;
    h.renderer.gpu_times.reset();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
    }
    h.render();
    assert_eq!(h.renderer.read_final().2, baseline.2, "inactive frame after contact shadows must be bit-identical");
    h.renderer.flush_gpu_times();
    assert_eq!(
        h.renderer.gpu_times.passes()[cs_idx].mean_ms,
        0.0,
        "inactive contact shadows pass after active frame must report 0.000 ms"
    );

    // 5. Overflow past MAX_CONTACT_SHADOWS drops cleanly and increments Renderer::dropped().
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        for i in 0..(MAX_CONTACT_SHADOWS + 5) {
            f.contact_shadow(Vec2::new((i % 70) as f32 + 5.0, 32.0), Vec2::new(4.0, 2.0)).layer(5);
        }
        assert_eq!(f.contact_shadow_count(), MAX_CONTACT_SHADOWS);
    }
    assert_eq!(h.renderer.dropped(), 5, "excess contact shadows beyond MAX_CONTACT_SHADOWS must increment dropped()");
    h.render();
}

#[test]
fn foreground_wall_occludes_contact_shadow_and_ledge_clips_to_drawn_geometry_not_sky() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    // Non-black sky so any accidental darkening of sky pixels would be immediately visible.
    h.renderer.settings.sky_top = Color::rgb8(100, 160, 220);
    h.renderer.settings.sky_bottom = Color::rgb8(100, 160, 220);

    // Floor platform covering left half only (x = 0..40, y = 20..52), right half (x = 40..80) is open sky.
    let floor = solid(&mut h, 40, 32, [200, 190, 170]);
    // Foreground pillar on layer 20 standing in front of part of the shadow (x = 24..32, y = 20..48).
    let wall = solid(&mut h, 8, 28, [220, 60, 60]);

    // Baseline without shadow.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::new(0.0, 20.0)).layer(2);
        f.sprite(wall, Vec2::new(24.0, 20.0)).layer(20);
    }
    h.render();
    let baseline = h.renderer.read_final();

    // Shadow centered right on the ledge edge (x=40, y=36) spanning both floor (x=20..40)
    // and open sky (x=40..60), overlapping the foreground wall (x=24..32) on layer 20.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::new(0.0, 20.0)).layer(2);
        f.sprite(wall, Vec2::new(24.0, 20.0)).layer(20);
        f.contact_shadow(Vec2::new(40.0, 36.0), Vec2::new(20.0, 8.0)).strength(0.75).softness(0.2).layer(10);
    }
    h.render();
    let shadowed = h.renderer.read_final();

    // Floor pixels inside the shadow (x=35, y=36) are clearly darkened.
    let floor_base = rgb(&baseline, 35, 36);
    let floor_shad = rgb(&shadowed, 35, 36);
    assert!(
        luma(floor_shad) + 100 < luma(floor_base),
        "floor pixel near ledge must be darkened: shad={floor_shad:?} base={floor_base:?}"
    );

    // Adjacent open sky pixels (x=41..58, y=32..40) inside the ellipse MUST remain 100% untouched!
    for y in 30..42 {
        for x in 40..60 {
            assert_eq!(rgb(&shadowed, x, y), rgb(&baseline, x, y), "sky pixel ({x}, {y}) past ledge must never be darkened by contact shadow");
        }
    }

    // Foreground wall on layer 20 (x=26..30, y=34..38) inside the shadow ellipse MUST remain 100% untouched!
    for y in 34..38 {
        for x in 26..30 {
            assert_eq!(
                rgb(&shadowed, x, y),
                rgb(&baseline, x, y),
                "foreground wall pixel ({x}, {y}) on higher layer must occlude contact shadow"
            );
        }
    }
}

#[test]
fn contact_shadow_works_cleanly_when_trails_are_enabled() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.trail_ticks = 8.0;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;

    let floor = solid(&mut h, W, H, [200, 180, 160]);
    let runner = solid(&mut h, 6, 6, [80, 220, 240]);

    // Frame 1: runner with trail + contact shadow at x=24.
    h.renderer.set_time(1, 0.0, 60.0);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        f.sprite(runner, Vec2::new(21.0, 20.0)).layer(10).trail(1.0);
        f.contact_shadow(Vec2::new(24.0, 34.0), Vec2::new(8.0, 4.0)).strength(0.7).softness(0.2).layer(5);
    }
    h.render();
    let img1 = h.renderer.read_final();
    let shadowed1 = rgb(&img1, 24, 34);
    let plain1 = rgb(&img1, 60, 34);
    assert!(
        luma(shadowed1) + 80 < luma(plain1),
        "contact shadow must darken floor when trail_ticks > 0: shadowed={shadowed1:?} plain={plain1:?}"
    );

    // Frame 2: runner and shadow move to x=56. Old shadow position (24, 34) must NOT ghost into trail history!
    h.renderer.set_time(2, 0.0, 60.0);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        f.sprite(runner, Vec2::new(53.0, 20.0)).layer(10).trail(1.0);
        f.contact_shadow(Vec2::new(56.0, 34.0), Vec2::new(8.0, 4.0)).strength(0.7).softness(0.2).layer(5);
    }
    h.render();
    let img2 = h.renderer.read_final();
    assert_eq!(rgb(&img2, 24, 34), [200, 180, 160], "previous frame's contact shadow must not leak into sprite trail history");
    assert!(
        luma(rgb(&img2, 56, 34)) + 80 < luma([200, 180, 160]),
        "new contact shadow position must darken floor with trails active"
    );
}

#[test]
fn sprite_builder_contact_shadow_anchors_at_bottom_center_obeys_chaining_after_call_and_stands_on_top() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;

    let floor = solid(&mut h, W, H, [200, 190, 175]);
    // 12x16 character sprite with top-left pivot (0, 0), bright red body.
    let actor = solid(&mut h, 12, 16, [230, 60, 60]);
    // Asymmetric pivot (2, 12) on 12x12 sprite to test flip_x chaining.
    let asym_px: Vec<u8> = (0..12 * 12).flat_map(|_| [60u8, 210, 80, 255]).collect();
    let asym = h.renderer.add_sprite(12, 12, &asym_px, None, (2, 12)).unwrap();

    // 1. `.layer(10)` chained AFTER `.contact_shadow(0.75)`:
    // Actor sits at x=34..46, y=20..36 -> bottom-center is (40, 36).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        f.sprite(actor, Vec2::new(34.0, 20.0)).contact_shadow(0.75).layer(10);
        assert_eq!(f.contact_shadow_count(), 1);
    }
    h.render();
    let img = h.renderer.read_final();
    // Actor's own body (including its bottom row y=35) must stand cleanly ON TOP of its shadow!
    assert_eq!(rgb(&img, 40, 28), [230, 60, 60], "actor center must not be darkened by its own contact shadow");
    assert_eq!(rgb(&img, 40, 35), [230, 60, 60], "actor bottom row must stand cleanly on top of its contact shadow");
    // Floor directly beneath bottom-center (40, 36..37) must be clearly darkened!
    let below = rgb(&img, 40, 36);
    let far = rgb(&img, 10, 10);
    assert!(luma(below) + 80 < luma(far), "floor beneath actor bottom-center must be darkened: below={below:?} far={far:?}");
    // Floor above actor head (40, 18) must be untouched!
    assert_eq!(rgb(&img, 40, 18), [200, 190, 175], "floor above actor head must stay untouched");

    // 2. `.flip_x(true)` chained AFTER `.contact_shadow(0.75)` on asymmetric pivot (2, 12):
    // Unflipped at (40, 36): spans x=38..50 (center 44). Flipped: pivot_x = 12 - 2 = 10 -> spans x=30..42 (center 36).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        f.sprite(asym, Vec2::new(40.0, 36.0)).contact_shadow(0.75).layer(10).flip_x(true);
    }
    h.render();
    let flip_img = h.renderer.read_final();
    assert!(
        luma(rgb(&flip_img, 36, 36)) + 80 < luma([200, 190, 175]),
        "flipped asymmetric sprite shadow must anchor under flipped center x=36: {:?}",
        rgb(&flip_img, 36, 36)
    );
    assert_eq!(rgb(&flip_img, 48, 36), [200, 190, 175], "unflipped side x=48 must stay untouched after flip_x");

    // 3. `.crop(8, 6)` chained AFTER `.contact_shadow(0.75)` anchors at cropped bottom-center (34+4=38, 20+6=26).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        f.sprite(actor, Vec2::new(34.0, 20.0)).contact_shadow(0.75).layer(10).crop(8, 6);
    }
    h.render();
    let crop_img = h.renderer.read_final();
    assert!(
        luma(rgb(&crop_img, 38, 26)) + 60 < luma([200, 190, 175]),
        "cropped sprite shadow must anchor at cropped bottom y=26: {:?}",
        rgb(&crop_img, 38, 26)
    );
    assert_eq!(rgb(&crop_img, 40, 36), [200, 190, 175], "uncropped bottom y=36 must stay untouched when sprite is cropped to height 6");

    // 4. `.scale(2.0, 2.0)` chained AFTER `.contact_shadow(0.75)` anchors at scaled bottom-center (28+12=40, 12+32=44).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        f.sprite(actor, Vec2::new(28.0, 12.0)).contact_shadow(0.75).layer(10).scale(2.0, 2.0);
    }
    h.render();
    let scale_img = h.renderer.read_final();
    assert!(
        luma(rgb(&scale_img, 40, 44)) + 80 < luma([200, 190, 175]),
        "scaled sprite shadow must anchor at scaled bottom y=44: {:?}",
        rgb(&scale_img, 40, 44)
    );

    // 5. Translucent sprite with `.contact_shadow(0.75)` still casts its shadow (resolved BEFORE translucent.prepare zeroes opacity!).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        f.sprite(actor, Vec2::new(34.0, 20.0)).contact_shadow(0.75).layer(10).translucent(Blend::Alpha);
    }
    h.render();
    let trans_img = h.renderer.read_final();
    assert!(
        luma(rgb(&trans_img, 40, 36)) + 80 < luma([200, 190, 175]),
        "translucent sprite must still emit its contact shadow before opacity is zeroed: {:?}",
        rgb(&trans_img, 40, 36)
    );

    // 6. Parallax layer: shadow follows the sprite's parallax-shifted screen position.
    h.renderer.set_layer(
        12,
        LayerCfg {
            parallax: Vec2::new(0.5, 0.5),
            ..Default::default()
        },
    );
    {
        let mut f = h.renderer.begin_frame();
        // Camera at (60, 48) -> top_left = (20, 16), origin = (12, 8).
        // Layer 12 parallax 0.5 -> scroll = floor((12, 8)*0.5 + 0.5) = (6, 4).
        // Sprite at (34, 20) -> internal top-left = (28, 16), virtual pixel = (20, 8), bottom-center virtual = (26, 24).
        f.camera(Vec2::new(60.0, 48.0));
        f.sprite(floor, Vec2::new(20.0, 16.0)).layer(0);
        f.sprite(actor, Vec2::new(34.0, 20.0)).contact_shadow(0.75).layer(12);
    }
    h.render();
    let par_img = h.renderer.read_final();
    assert!(
        luma(rgb(&par_img, 26, 24)) + 80 < luma([200, 190, 175]),
        "parallax sprite shadow must anchor at parallax-shifted bottom-center (26, 24): {:?}",
        rgb(&par_img, 26, 24)
    );

    // 7. Combined standalone + sprite-attached overflow counts cleanly in Renderer::dropped(),
    // and ui_sprite / StaticBatch ignore `.contact_shadow()`.
    let mut batch = StaticBatch::new();
    batch.sprite(actor, Vec2::new(10.0, 10.0)).contact_shadow(0.5);
    assert_eq!(batch.dropped(), 0);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.ui_sprite(actor, Vec2::ZERO).contact_shadow(0.5);
        assert_eq!(f.contact_shadow_count(), 0, "ui_sprite must ignore contact_shadow");
        for i in 0..200 {
            f.contact_shadow(Vec2::new((i % 70) as f32, 32.0), Vec2::new(4.0, 2.0)).layer(5);
        }
        for i in 0..70 {
            f.sprite(actor, Vec2::new((i % 60) as f32, 20.0)).contact_shadow(0.5).layer(10);
        }
        assert_eq!(f.contact_shadow_count(), MAX_CONTACT_SHADOWS);
    }
    assert_eq!(h.renderer.dropped(), 14, "200 standalone + 70 sprite shadows should drop 14");
    h.render();
}

struct TempShaders(PathBuf);

impl TempShaders {
    fn copy_engine(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("voidlith-contact-shadow-hr-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/shaders"));
        for entry in std::fs::read_dir(&src).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|s| s.to_str()) == Some("wgsl") {
                std::fs::copy(&path, dir.join(path.file_name().unwrap())).unwrap();
            }
        }
        Self(dir)
    }
}

impl Drop for TempShaders {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
struct ContactShadowReloadGame {
    floor: Sprite,
}

impl ContactShadowReloadGame {
    fn init(ctx: &mut Ctx) -> Self {
        let dir = HOT_RELOAD_DIR.with(|c| c.borrow().clone().expect("HOT_RELOAD_DIR set"));
        ctx.hot_reload.enabled = true;
        ctx.gfx.set_engine_shader_dir(Some(dir));
        ctx.gfx.settings.lighting = false;
        ctx.gfx.settings.sky_top = Color::BLACK;
        ctx.gfx.settings.sky_bottom = Color::BLACK;
        let px: Vec<u8> = (0..W * H).flat_map(|_| [220u8, 220, 220, 255]).collect();
        let floor = ctx.gfx.add_sprite(W, H, &px, None, (0, 0)).unwrap();
        ContactShadowReloadGame { floor }
    }
}

impl Game for ContactShadowReloadGame {

    fn update(&mut self, _ctx: &mut Ctx) {}

    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(self.floor, Vec2::ZERO).layer(0);
        f.contact_shadow(Vec2::new(40.0, 32.0), Vec2::new(12.0, 6.0)).strength(0.5).softness(0.0).layer(5);
    }
}

#[test]
fn contact_shadow_shader_hot_reloads_cleanly() {
    let dir = TempShaders::copy_engine("cs");
    HOT_RELOAD_DIR.with(|c| *c.borrow_mut() = Some(dir.0.clone()));
    let mut config = Config::new("contact_shadow_hot_reload");
    config.gfx = cfg();
    let mut h = HeadlessGame::new(&config, 1, ContactShadowReloadGame::init).unwrap();
    h.engine.hot_reload.enabled = true;
    h.step();

    // Baseline: strength 0.5 darkens [220,220,220] substantially but leaves it clearly > 80.
    let before = h.engine.renderer.read_final();
    let px_before = rgb(&before, 40, 32);
    assert!(px_before[0] > 80 && px_before[0] < 190, "baseline strength=0.5 contact shadow must darken floor partway: {px_before:?}");

    // Edit contact_shadow.wgsl to force full blackout (alpha = 1.0) and verify hot reload applies it.
    let path = dir.0.join("contact_shadow.wgsl");
    let orig = std::fs::read_to_string(&path).unwrap();
    let edited = orig.replacen("return vec4f(0.0, 0.0, 0.0, alpha);", "return vec4f(0.0, 0.0, 0.0, 1.0);", 1);
    assert_ne!(orig, edited, "expected return line in contact_shadow.wgsl");
    std::fs::write(&path, &edited).unwrap();
    for _ in 0..32 {
        h.step();
    }
    assert!(h.engine.renderer.shader_errors().is_empty(), "unexpected reload errors: {:?}", h.engine.renderer.shader_errors());
    let after = h.engine.renderer.read_final();
    assert_eq!(rgb(&after, 40, 32), [0, 0, 0], "reloaded contact_shadow.wgsl must take effect");

    // Syntax error in contact_shadow.wgsl reports contact_shadow.wgsl and keeps the previous working pipeline.
    std::fs::write(&path, "fn broken( {").unwrap();
    for _ in 0..32 {
        h.step();
    }
    let errs = h.engine.renderer.take_shader_errors();
    assert!(errs.iter().any(|e| e.contains("contact_shadow.wgsl")), "expected contact_shadow.wgsl error, got {errs:?}");
    let kept = h.engine.renderer.read_final();
    assert_eq!(rgb(&kept, 40, 32), [0, 0, 0], "broken reload must keep previous contact shadow pipeline");
}

#[test]
fn steady_state_contact_shadow_recording_performs_zero_heap_allocations() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    let floor = solid(&mut h, W, H, [200, 190, 175]);
    let actor = solid(&mut h, 12, 16, [230, 60, 60]);

    let record_active = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
        for i in 0..32 {
            f.contact_shadow(Vec2::new(8.0 + (i % 8) as f32 * 8.0, 16.0 + (i / 8) as f32 * 8.0), Vec2::new(5.0, 2.5))
                .strength(0.5)
                .softness(0.5)
                .layer(5);
        }
        for i in 0..32 {
            f.sprite(actor, Vec2::new(6.0 + (i % 8) as f32 * 8.0, 12.0 + (i / 8) as f32 * 8.0))
                .contact_shadow(0.45)
                .layer(10)
                .flip_x(i % 2 == 0);
        }
    };
    let record_inactive = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(floor, Vec2::ZERO).layer(0);
    };

    // Warm-up.
    record_active(&mut h.renderer);
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for i in 0..10 {
        if i % 2 == 0 {
            record_active(&mut h.renderer);
        } else {
            record_inactive(&mut h.renderer);
        }
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "steady-state contact shadow recording allocated {} times", after - before);
}

#[test]
fn sprite_contact_shadow_on_layer_zero_never_self_shadows() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    let hero = solid(&mut h, 10, 12, [220, 180, 120]);

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(hero, Vec2::new(30.0, 24.0)).layer(0);
    }
    h.render();
    let baseline = h.renderer.read_final();

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(hero, Vec2::new(30.0, 24.0)).layer(0).contact_shadow(0.8);
    }
    h.render();
    let with_shadow = h.renderer.read_final();

    assert_eq!(with_shadow.2, baseline.2, "a layer-0 sprite with .contact_shadow() must never darken its own feet");
}
