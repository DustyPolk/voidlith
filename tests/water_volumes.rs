//! 2D water volume rendering pass integration tests.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::water::MAX_WATER_VOLUMES;
use voidlith::sim::{MAX_WATER_COLS, WaterSurface};
use voidlith::sim::bubbles::Bubbles;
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
        max_sprites: 128,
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

#[test]
fn water_volume_renders_crisp_meniscus_highlight_skips_when_empty_and_counts_overflow() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.gpu_timings = true;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;

    // Timer row ordering: volumetrics < water < bloom.
    let names: Vec<&str> = h.renderer.gpu_times.passes().iter().map(|p| p.name).collect();
    let vol_idx = names.iter().position(|&n| n == "volumetrics").expect("volumetrics timer row");
    let water_idx = names.iter().position(|&n| n == "water").expect("water timer row");
    let bloom_idx = names.iter().position(|&n| n == "bloom").expect("bloom timer row");
    assert!(vol_idx < water_idx && water_idx < bloom_idx, "expected volumetrics < water < bloom, got {names:?}");

    // 1. Inactive frame: 0.000 ms for "water" and baseline black output.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        assert_eq!(f.water_volume_count(), 0);
    }
    h.render();
    let baseline = h.renderer.read_final();
    h.renderer.flush_gpu_times();
    assert_eq!(h.renderer.gpu_times.passes()[water_idx].mean_ms, 0.0, "inactive water pass must report 0.000 ms");

    // 2. Single flat water volume spanning x=10..70, y=32..56 with bright white meniscus highlight.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.water(Vec2::new(10.0, 32.0), Vec2::new(60.0, 24.0))
            .shallow(Color::linear(0.05, 0.35, 0.55))
            .deep(Color::linear(0.01, 0.05, 0.15))
            .opacity(0.85)
            .reflection(0.0)
            .caustics(0.0)
            .foam(0.0, Color::WHITE)
            .surface_highlight(Color::WHITE)
            .layer(10);
        assert_eq!(f.water_volume_count(), 1);
    }
    h.render();
    let img = h.renderer.read_final();
    h.renderer.flush_gpu_times();

    // Above waterline (y=31) and outside horizontal bounds (x=5) stay pure black.
    assert_eq!(rgb(&img, 40, 31), [0, 0, 0], "pixel just above waterline must stay untouched");
    assert_eq!(rgb(&img, 5, 40), [0, 0, 0], "pixel left of volume must stay untouched");
    assert_eq!(rgb(&img, 75, 40), [0, 0, 0], "pixel right of volume must stay untouched");
    assert_eq!(rgb(&img, 40, 56), [0, 0, 0], "pixel below volume must stay untouched");

    // Crisp 1px surface meniscus highlight at y=32.
    let meniscus = rgb(&img, 40, 32);
    let below_meniscus = rgb(&img, 40, 33);
    assert!(
        meniscus[0] > 200 && meniscus[1] > 200 && meniscus[2] > 200,
        "meniscus at y=32 must be bright white highlight: {meniscus:?}"
    );
    assert!(
        below_meniscus[2] > below_meniscus[0] && below_meniscus[0] < 160,
        "row y=33 right below meniscus must be water tint, not smeared highlight: {below_meniscus:?}"
    );

    // 3. Subsequent inactive frame is bit-identical to baseline and reports 0.000 ms.
    h.renderer.gpu_times.reset();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
    h.render();
    assert_eq!(h.renderer.read_final().2, baseline.2, "inactive frame after water must be bit-identical");
    h.renderer.flush_gpu_times();
    assert_eq!(h.renderer.gpu_times.passes()[water_idx].mean_ms, 0.0, "inactive water pass after active frame must report 0.000 ms");

    // 4. Overflow past MAX_WATER_VOLUMES drops cleanly and increments Renderer::dropped().
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        for i in 0..(MAX_WATER_VOLUMES + 4) {
            f.water(Vec2::new(4.0 + i as f32, 32.0), Vec2::new(10.0, 10.0)).layer(10);
        }
        assert_eq!(f.water_volume_count(), MAX_WATER_VOLUMES);
    }
    assert_eq!(h.renderer.dropped(), 4, "excess volumes beyond MAX_WATER_VOLUMES must increment dropped()");
    h.render();
}

#[test]
fn water_reflects_bright_overhead_sprites_and_respects_reflection_strength() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    // Bright red overhead lantern sprite at x=30..50, y=20..30 (just above waterline y=32).
    let red_overhead = solid(&mut h, 20, 10, [240, 20, 20]);

    let render_with_refl = |h: &mut Headless, refl: f32| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(red_overhead, Vec2::new(30.0, 20.0)).layer(5);
        f.water(Vec2::new(10.0, 32.0), Vec2::new(60.0, 28.0))
            .shallow(Color::linear(0.0, 0.15, 0.35))
            .deep(Color::linear(0.0, 0.05, 0.15))
            .opacity(0.6)
            .reflection(refl)
            .refraction(0.0)
            .caustics(0.0)
            .foam(0.0, Color::WHITE)
            .surface_highlight(Color::BLACK)
            .layer(10);
        drop(f);
        h.render();
        h.renderer.read_final()
    };

    let no_refl = render_with_refl(&mut h, 0.0);
    let with_refl = render_with_refl(&mut h, 0.85);

    // At y=38 (6 px below waterline y=32), mirrors y=32-6=26 which is right inside the red sprite!
    let r_off = rgb(&no_refl, 40, 38);
    let r_on = rgb(&with_refl, 40, 38);
    let r_side = rgb(&with_refl, 18, 38); // x=18 has black sky overhead
    assert!(
        r_on[0] > r_off[0] + 80 && r_on[0] > r_side[0] + 80,
        "mirrored red overhead sprite must brighten red channel inside water: on={r_on:?} off={r_off:?} side={r_side:?}"
    );
    // Above waterline stays untouched red.
    assert_eq!(rgb(&with_refl, 40, 25), [240, 20, 20]);
}

#[test]
fn submerged_sprite_is_refracted_and_depth_tinted_from_shallow_to_deep() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    // Tall white vertical pillar submerged from y=32..60 on layer 5 (behind water layer 10).
    let white_bar = solid(&mut h, 4, 28, [230, 230, 230]);

    let render_water = |h: &mut Headless, refraction: f32, tick: u64| {
        h.renderer.set_time(tick, 0.0, 60.0);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(white_bar, Vec2::new(38.0, 32.0)).layer(5);
        f.water(Vec2::new(10.0, 32.0), Vec2::new(60.0, 28.0))
            .shallow(Color::linear(0.0, 0.65, 0.85))
            .deep(Color::linear(0.0, 0.03, 0.12))
            .opacity(0.6)
            .reflection(0.0)
            .refraction(refraction)
            .caustics(0.0)
            .foam(0.0, Color::WHITE)
            .surface_highlight(Color::BLACK)
            .layer(10);
        drop(f);
        h.render();
        h.renderer.read_final()
    };

    let still = render_water(&mut h, 0.0, 0);
    // Shallow row (y=34) must be noticeably brighter/more cyan than deep row (y=56) both on the bar and in open water.
    let shallow_open = rgb(&still, 20, 34);
    let deep_open = rgb(&still, 20, 56);
    assert!(
        shallow_open[1] > deep_open[1] + 50 && shallow_open[2] > deep_open[2] + 50,
        "shallow water must tint brighter than deep water: shallow={shallow_open:?} deep={deep_open:?}"
    );
    let shallow_bar = rgb(&still, 40, 34);
    let deep_bar = rgb(&still, 40, 56);
    assert!(
        shallow_bar[0] > shallow_open[0] + 40,
        "submerged white bar must remain visible through shallow water: bar={shallow_bar:?} open={shallow_open:?}"
    );
    assert!(
        shallow_bar[1] > deep_bar[1] + 30,
        "submerged bar must darken/absorb with depth: shallow={shallow_bar:?} deep={deep_bar:?}"
    );

    // With refraction > 0, the vertical bar's horizontal silhouette must displace across rows compared to refraction = 0.
    let refracted = render_water(&mut h, 3.0, 0);
    let diffs = (34..58)
        .flat_map(|y| (34..46).map(move |x| (x, y)))
        .filter(|&(x, y)| rgb(&still, x, y) != rgb(&refracted, x, y))
        .count();
    assert!(diffs > 12, "refraction must horizontally displace the submerged bar pixels; diffs={diffs}");
}

#[test]
fn foreground_layer_occludes_water_while_submerged_layer_appears_behind_it() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    let fg_red = solid(&mut h, 10, 24, [240, 40, 40]);
    let bg_yellow = solid(&mut h, 10, 24, [240, 240, 40]);

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        // Submerged sprite on layer 5 (behind water layer 10) at x=20..30.
        f.sprite(bg_yellow, Vec2::new(20.0, 34.0)).layer(5);
        // Foreground pillar on layer 15 (in front of water layer 10) at x=50..60.
        f.sprite(fg_red, Vec2::new(50.0, 34.0)).layer(15);
        f.water(Vec2::new(10.0, 32.0), Vec2::new(60.0, 28.0))
            .shallow(Color::linear(0.0, 0.2, 0.8))
            .deep(Color::linear(0.0, 0.1, 0.5))
            .opacity(0.65)
            .reflection(0.0)
            .refraction(0.0)
            .caustics(0.0)
            .foam(0.0, Color::WHITE)
            .surface_highlight(Color::WHITE)
            .layer(10);
    }
    h.render();
    let img = h.renderer.read_final();

    // Foreground red pillar at layer 15 must occlude water completely: exact [240, 40, 40].
    assert_eq!(rgb(&img, 55, 42), [240, 40, 40], "foreground sprite at layer 15 must occlude water untouched");
    // Submerged yellow sprite at layer 5 must be tinted blue-ish by water (blue raised, red/green attenuated).
    let sub = rgb(&img, 25, 42);
    assert!(sub[2] > 100 && sub[0] < 220 && sub[0] > 60, "submerged sprite at layer 5 must be visible AND tinted by water: {sub:?}");
}

fn luma(c: [u8; 3]) -> u32 {
    c[0] as u32 + c[1] as u32 + c[2] as u32
}

#[test]
fn caustics_are_light_modulated_world_anchored_and_animated_over_time() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::BLACK;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    // Submerged neutral stone backdrop behind the water so Pass 5 writes direct light into `t.light`.
    let backdrop = solid(&mut h, 64, 30, [40, 40, 50]);

    let render_at = |h: &mut Headless, tick: u64, caustics: f32, cam_x: f32| {
        h.renderer.set_time(tick, 0.0, 60.0);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(cam_x, H as f32 * 0.5));
        f.sprite(backdrop, Vec2::new(8.0, 30.0)).layer(5);
        // Bright point light on the left side of the pond (x=24, y=42), dark on the right (x=62).
        f.light(Light::point(Vec2::new(24.0, 42.0), 22.0).color(Color::WHITE).intensity(1.8).shadow(Shadow::None));
        f.water(Vec2::new(8.0, 30.0), Vec2::new(64.0, 30.0))
            .shallow(Color::linear(0.05, 0.25, 0.45))
            .deep(Color::linear(0.02, 0.1, 0.2))
            .opacity(0.6)
            .reflection(0.0)
            .refraction(0.0)
            .caustics(caustics)
            .caustics_scale(10.0)
            .foam(0.0, Color::WHITE)
            .surface_highlight(Color::BLACK)
            .layer(10);
        drop(f);
        h.render();
        h.renderer.read_final()
    };

    let no_caustics = render_at(&mut h, 0, 0.0, W as f32 * 0.5);
    let t0 = render_at(&mut h, 0, 0.9, W as f32 * 0.5);
    let t1 = render_at(&mut h, 30, 0.9, W as f32 * 0.5);

    // Under the light (x=14..34, y=34..52): caustics add visible brightness over no_caustics.
    let lit_gain: i64 = (34..52)
        .flat_map(|y| (14..34).map(move |x| (x, y)))
        .map(|(x, y)| luma(rgb(&t0, x, y)) as i64 - luma(rgb(&no_caustics, x, y)) as i64)
        .sum();
    // In the unlit right half (x=54..68, y=34..52): zero light -> caustics stay dark.
    let dark_gain: i64 = (34..52)
        .flat_map(|y| (54..68).map(move |x| (x, y)))
        .map(|(x, y)| luma(rgb(&t0, x, y)) as i64 - luma(rgb(&no_caustics, x, y)) as i64)
        .sum();
    assert!(lit_gain > 3000, "caustics must brighten lit water region significantly; lit_gain={lit_gain}");
    assert_eq!(dark_gain, 0, "caustics in unlit pitch-black water must stay zero; dark_gain={dark_gain}");

    // Advancing time animates the caustic pattern in the lit region.
    let anim_diffs = (34..52).flat_map(|y| (14..34).map(move |x| (x, y))).filter(|&(x, y)| rgb(&t0, x, y) != rgb(&t1, x, y)).count();
    assert!(anim_diffs > 30, "caustics must animate across time; diffs={anim_diffs}");

    // Camera pan keeps caustics world-anchored (shifting camera +4 px shifts screen pixel -4 px).
    let panned = render_at(&mut h, 0, 0.9, W as f32 * 0.5 + 4.0);
    for y in 36..48 {
        for x in 18..30 {
            assert_eq!(rgb(&t0, x, y), rgb(&panned, x - 4, y), "caustics swam across camera pan at ({x}, {y})");
        }
    }
}

#[test]
fn sdf_shoreline_foam_renders_next_to_occluders_with_lighting_both_on_and_off() {
    for lighting in [true, false] {
        let mut h = Headless::new(cfg(), 1).unwrap();
        h.renderer.settings.lighting = lighting;
        h.renderer.settings.ambient = Color::linear(0.5, 0.5, 0.5);
        h.renderer.settings.sky_top = Color::BLACK;
        h.renderer.settings.sky_bottom = Color::BLACK;
        // Solid shadow-casting shore wall at x=16..24, y=28..58 (layer 15, in front of water layer 10).
        let wall = solid(&mut h, 8, 30, [60, 50, 45]);

        let render_foam = |h: &mut Headless, foam_width: f32| {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
            f.sprite(wall, Vec2::new(16.0, 28.0)).layer(15).casts_shadow();
            f.water(Vec2::new(10.0, 32.0), Vec2::new(60.0, 26.0))
                .shallow(Color::linear(0.02, 0.12, 0.25))
                .deep(Color::linear(0.01, 0.06, 0.14))
                .opacity(0.85)
                .reflection(0.0)
                .refraction(0.0)
                .caustics(0.0)
                .foam(foam_width, Color::WHITE)
                .surface_highlight(Color::BLACK)
                .layer(10);
            drop(f);
            h.render();
            h.renderer.read_final()
        };

        let no_foam = render_foam(&mut h, 0.0);
        let with_foam = render_foam(&mut h, 4.0);

        // Immediately outside the right edge of the wall (wall ends at x=24 -> x=24 is sdf=1, x=25 is sdf=2).
        let near_shore = rgb(&with_foam, 24, 44);
        let near_shore_off = rgb(&no_foam, 24, 44);
        // Far from the wall (x=54 -> sdf=30 >> foam_width=4).
        let open_water = rgb(&with_foam, 54, 44);
        let open_water_off = rgb(&no_foam, 54, 44);

        assert!(
            luma(near_shore) > luma(near_shore_off) + 150 && luma(near_shore) > luma(open_water) + 150,
            "lighting={lighting}: shoreline pixel (24, 44) must show bright SDF foam: near={near_shore:?} off={near_shore_off:?} open={open_water:?}"
        );
        assert_eq!(open_water, open_water_off, "lighting={lighting}: open water far from occluders must be unaffected by shoreline foam");
    }
}

#[test]
fn attached_splashed_water_surface_displaces_waterline_and_ripples_across_ticks() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;

    let mut surf = WaterSurface::new(10.0, 70.0, 32.0, 31); // 2 px spacing

    let render_surf = |h: &mut Headless, surf: &WaterSurface, tick: u64, alpha: f32| {
        h.renderer.set_time(tick, alpha, 60.0);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.water(Vec2::new(10.0, 32.0), Vec2::new(60.0, 26.0))
            .surface(surf)
            .shallow(Color::linear(0.05, 0.35, 0.65))
            .deep(Color::linear(0.01, 0.08, 0.22))
            .opacity(0.9)
            .reflection(0.0)
            .refraction(0.0)
            .caustics(0.0)
            .foam(0.0, Color::WHITE)
            .surface_highlight(Color::WHITE)
            .layer(10);
        drop(f);
        h.render();
        h.renderer.read_final()
    };

    // Helper: find the topmost non-black pixel y in column x (the rendered meniscus waterline).
    let waterline_y = |img: &(u32, u32, Vec<u8>), x: u32| -> Option<u32> { (16..56).find(|&y| luma(rgb(img, x, y)) > 30) };

    // Rest surface: flat waterline at y = 32 across the volume.
    let rest_img = render_surf(&mut h, &surf, 0, 1.0);
    assert_eq!(waterline_y(&rest_img, 40), Some(32), "rest waterline at center must be y=32");
    assert_eq!(waterline_y(&rest_img, 24), Some(32), "rest waterline at x=24 must be y=32");

    // Downward splash at center (x=40) creates a deep trough (+y) at center, then rebounds into an upward crest (-y)!
    surf.splash(40.0, 6.0, 6.0);
    let mut max_center_y = 32u32;
    let mut min_center_y = 32u32;
    let mut side_moved = false;
    for tick in 1..45 {
        surf.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
        let img = render_surf(&mut h, &surf, tick, 1.0);
        let cy = waterline_y(&img, 40).expect("center waterline visible");
        let sy = waterline_y(&img, 24).expect("side waterline visible");
        max_center_y = max_center_y.max(cy);
        min_center_y = min_center_y.min(cy);
        if sy != 32 {
            side_moved = true;
        }
    }
    assert!(max_center_y >= 35, "downward splash must push rendered waterline down; max_y={max_center_y}");
    assert!(min_center_y <= 30, "spring rebound must lift rendered waterline above rest min.y; min_y={min_center_y}");
    assert!(side_moved, "propagating splash ripples must visibly displace waterline away from splash center");

    // Verify sub-tick alpha interpolation: construct a step where prev_height = 0 and height = -6.
    let mut interp = WaterSurface::new(10.0, 70.0, 32.0, 16);
    for i in 0..interp.cols() {
        interp.prev_height[i] = 0.0;
        interp.height[i] = -6.0;
    }
    let at_0 = render_surf(&mut h, &interp, 1, 0.0);
    let at_half = render_surf(&mut h, &interp, 1, 0.5);
    let at_1 = render_surf(&mut h, &interp, 1, 1.0);
    assert_eq!(waterline_y(&at_0, 40), Some(32), "alpha=0.0 uses prev_height (y=32)");
    assert_eq!(waterline_y(&at_half, 40), Some(29), "alpha=0.5 interpolates halfway (y=29)");
    assert_eq!(waterline_y(&at_1, 40), Some(26), "alpha=1.0 uses height (y=26)");
}

struct TempShaders(PathBuf);

impl TempShaders {
    fn copy_engine(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("voidlith-water-hr-{tag}-{}-{n}", std::process::id()));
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
struct WaterReloadGame;

impl WaterReloadGame {
    fn init(ctx: &mut Ctx) -> Self {
        let dir = HOT_RELOAD_DIR.with(|c| c.borrow().clone().expect("HOT_RELOAD_DIR set"));
        ctx.hot_reload.enabled = true;
        ctx.gfx.set_engine_shader_dir(Some(dir));
        ctx.gfx.settings.lighting = false;
        ctx.gfx.settings.sky_top = Color::BLACK;
        ctx.gfx.settings.sky_bottom = Color::BLACK;
        WaterReloadGame
    }
}

impl Game for WaterReloadGame {

    fn update(&mut self, _ctx: &mut Ctx) {}

    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.water(Vec2::new(10.0, 32.0), Vec2::new(60.0, 24.0))
            .shallow(Color::linear(0.0, 0.5, 0.8))
            .deep(Color::linear(0.0, 0.5, 0.8))
            .opacity(1.0)
            .reflection(0.0)
            .refraction(0.0)
            .caustics(0.0)
            .foam(0.0, Color::WHITE)
            .surface_highlight(Color::BLACK)
            .layer(10);
    }
}

#[test]
fn water_shader_hot_reloads_cleanly() {
    let dir = TempShaders::copy_engine("water");
    HOT_RELOAD_DIR.with(|c| *c.borrow_mut() = Some(dir.0.clone()));
    let mut config = Config::new("water_hot_reload");
    config.gfx = cfg();
    let mut h = HeadlessGame::new(&config, 1, WaterReloadGame::init).unwrap();
    h.engine.hot_reload.enabled = true;
    h.step();

    // Baseline: cyan-blue water (red == 0, blue > 180).
    let before = h.engine.renderer.read_final();
    let px_before = rgb(&before, 40, 44);
    assert!(px_before[0] < 10 && px_before[2] > 180, "baseline water must be blue-cyan: {px_before:?}");

    // Edit water.wgsl to force bright red output and verify hot reload picks it up.
    let path = dir.0.join("water.wgsl");
    let orig = std::fs::read_to_string(&path).unwrap();
    let edited = orig.replacen("return vec4f(max(color, vec3f(0.0)), 1.0);", "return vec4f(1.0, 0.0, 0.0, 1.0);", 1);
    assert_ne!(orig, edited, "expected return line in water.wgsl");
    std::fs::write(&path, &edited).unwrap();
    for _ in 0..32 {
        h.step();
    }
    assert!(h.engine.renderer.shader_errors().is_empty(), "unexpected reload errors: {:?}", h.engine.renderer.shader_errors());
    let after = h.engine.renderer.read_final();
    assert_eq!(rgb(&after, 40, 44), [255, 0, 0], "reloaded water.wgsl must take effect");

    // Syntax error in water.wgsl reports water.wgsl and keeps the previous working pipeline.
    std::fs::write(&path, "fn broken( {").unwrap();
    for _ in 0..32 {
        h.step();
    }
    let errs = h.engine.renderer.take_shader_errors();
    assert!(errs.iter().any(|e| e.contains("water.wgsl")), "expected water.wgsl error, got {errs:?}");
    let kept = h.engine.renderer.read_final();
    assert_eq!(rgb(&kept, 40, 44), [255, 0, 0], "broken reload must keep previous water pipeline");
}

#[test]
fn steady_state_water_recording_performs_zero_heap_allocations() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    let mut surf = WaterSurface::new(10.0, 70.0, 32.0, MAX_WATER_COLS);
    surf.splash(40.0, 4.0, 8.0);
    surf.tick(&Bubbles::EMPTY, 1.0, 0.3, 64.0, 0.02, 1);

    let record_active = |r: &mut Renderer, s: &WaterSurface| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.water(Vec2::new(10.0, 32.0), Vec2::new(60.0, 24.0))
            .surface(s)
            .shallow(Color::linear(0.06, 0.34, 0.48))
            .deep(Color::linear(0.015, 0.07, 0.18))
            .opacity(0.6)
            .reflection(0.45)
            .refraction(2.0)
            .caustics(0.35)
            .caustics_scale(16.0)
            .foam(3.0, Color::WHITE)
            .surface_highlight(Color::WHITE)
            .layer(10);
        // Flat volume without attached WaterSurface.
        f.water(Vec2::new(0.0, 50.0), Vec2::new(20.0, 10.0)).layer(8);
    };
    let record_inactive = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    };

    // Warm-up.
    record_active(&mut h.renderer, &surf);
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for i in 0..10 {
        if i % 2 == 0 {
            record_active(&mut h.renderer, &surf);
        } else {
            record_inactive(&mut h.renderer);
        }
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "steady-state Frame::water recording allocated {} times", after - before);
}

#[test]
fn water_volume_output_snaps_strictly_to_active_palette() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.35, 0.4, 0.5);
    h.renderer.settings.sky_top = Color::hex(0x1a1c2c);
    h.renderer.settings.sky_bottom = Color::hex(0x3b5dc9);
    let palette_hex = [
        0x1a1c2c, 0x5d275d, 0xb13e53, 0xef7d57, 0xffcd75, 0xa7f070, 0x38b764, 0x257179, 0x29366f, 0x3b5dc9, 0x41a6f6, 0x73eff7, 0xf4f4f4,
    ];
    let allowed: Vec<[u8; 3]> = palette_hex.iter().map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]).collect();
    h.renderer.set_palette(Some(Palette::from_hex(&palette_hex)));

    let wall = solid(&mut h, 8, 28, [177, 62, 83]);
    let lantern = solid(&mut h, 10, 6, [255, 205, 117]);
    let mut surf = WaterSurface::new(8.0, 72.0, 32.0, 32);
    surf.splash(40.0, 4.0, 6.0);
    surf.tick(&Bubbles::EMPTY, 1.0, 0.4, 64.0, 0.03, 1);

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(wall, Vec2::new(14.0, 28.0)).layer(15).casts_shadow();
        f.sprite(lantern, Vec2::new(35.0, 22.0)).layer(5).emissive(1.2);
        f.light(Light::point(Vec2::new(40.0, 34.0), 36.0).color(Color::hex(0xffcd75)).intensity(1.5));
        f.water(Vec2::new(8.0, 32.0), Vec2::new(64.0, 28.0))
            .surface(&surf)
            .shallow(Color::hex(0x41a6f6))
            .deep(Color::hex(0x29366f))
            .opacity(0.65)
            .reflection(0.55)
            .refraction(2.0)
            .caustics(0.5)
            .foam(4.0, Color::hex(0xf4f4f4))
            .surface_highlight(Color::hex(0x73eff7))
            .layer(10);
    }
    h.render();
    let img = h.renderer.read_final();
    for y in 0..H {
        for x in 0..W {
            let px = rgb(&img, x, y);
            assert!(allowed.contains(&px), "off-palette pixel {px:?} at ({x}, {y})");
        }
    }
}

#[test]
fn zero_refraction_stays_unshifted_on_waves_and_fractional_min_x_keeps_full_span() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    let stripe = solid(&mut h, 2, 20, [255, 40, 40]);

    let mut surf = WaterSurface::new(10.5, 60.5, 28.0, 32);
    surf.splash(35.0, 12.0, 8.0);
    for t in 1..=3 {
        surf.tick(&Bubbles::EMPTY, 0.0, 0.0, 64.0, 0.0, t);
    }

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(stripe, Vec2::new(34.0, 32.0)).layer(5);
        f.water(Vec2::new(10.5, 28.0), Vec2::new(50.0, 24.0))
            .surface(&surf)
            .shallow(Color::linear(0.1, 0.3, 0.7))
            .deep(Color::linear(0.1, 0.3, 0.7))
            .opacity(0.25)
            .reflection(0.0)
            .refraction(0.0)
            .caustics(0.0)
            .foam(0.0, Color::WHITE)
            .surface_highlight(Color::linear(0.2, 0.9, 1.0))
            .layer(10);
    }
    h.render();
    let img = h.renderer.read_final();

    // With refraction = 0.0, the red submerged stripe stays strictly inside x = 34..36 at y = 42.
    assert!(rgb(&img, 34, 42)[0] > 140 && rgb(&img, 35, 42)[0] > 140, "stripe missing at x=34..36");
    assert!(rgb(&img, 33, 42)[0] < 60 && rgb(&img, 36, 42)[0] < 60, "refraction(0.0) shifted submerged stripe across wave slope");

    // Fractional min.x = 10.5 -> floor(10.5) = 10 must be covered inside the volume (not dropped by vertex quad).
    assert!(rgb(&img, 10, 42)[2] > 20, "left edge column x=10 was dropped on fractional min.x=10.5: {:?}", rgb(&img, 10, 42));
}

#[test]
fn calm_water_volume_shows_idle_wave_motion_and_zero_stays_flat() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;

    let mut living = WaterSurface::new(10.0, 70.0, 32.0, 31);
    let mut flat = WaterSurface::new(10.0, 70.0, 32.0, 31).idle_wave(0.0);

    let render_surf = |h: &mut Headless, surf: &WaterSurface, tick: u64| {
        h.renderer.set_time(tick, 1.0, 60.0);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.water(Vec2::new(10.0, 32.0), Vec2::new(60.0, 26.0))
            .surface(surf)
            .shallow(Color::linear(0.05, 0.35, 0.65))
            .deep(Color::linear(0.01, 0.08, 0.22))
            .opacity(0.9)
            .reflection(0.0)
            .refraction(0.0)
            .caustics(0.0)
            .foam(0.0, Color::WHITE)
            .surface_highlight(Color::WHITE)
            .layer(10);
        drop(f);
        h.render();
        h.renderer.read_final()
    };
    let waterline_y = |img: &(u32, u32, Vec<u8>), x: u32| -> Option<u32> { (16..56).find(|&y| luma(rgb(img, x, y)) > 30) };

    let mut saw_above = false;
    let mut saw_below = false;
    for tick in 1..=200 {
        living.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
        flat.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
        if tick % 4 != 0 {
            continue;
        }
        let living_img = render_surf(&mut h, &living, tick);
        let flat_img = render_surf(&mut h, &flat, tick);
        for x in (14..66).step_by(4) {
            let ly = waterline_y(&living_img, x).expect("living calm waterline visible");
            assert!((30..=34).contains(&ly), "default calm idle wave must stay gently bounded near y=32, got y={ly} at x={x} tick={tick}");
            if ly < 32 {
                saw_above = true;
            }
            if ly > 32 {
                saw_below = true;
            }
            let fy = waterline_y(&flat_img, x).expect("flat waterline visible");
            assert_eq!(fy, 32, "idle_wave(0.0) must keep rendered waterline strictly flat at y=32, got y={fy} at x={x} tick={tick}");
        }
    }
    assert!(saw_above, "default calm Water Volume must visibly crest above rest y=32 under zero wind");
    assert!(saw_below, "default calm Water Volume must visibly dip below rest y=32 under zero wind");
}
