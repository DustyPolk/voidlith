//! GPU SDF Fog of War integration tests (ADR-0003).

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::gfx::fog::{FogSettings, FogViewer, MAX_FOG_VIEWERS};
use voidlith::sim::FogMap;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

fn small() -> GfxConfig {
    GfxConfig {
        virtual_size: (96, 48),
        guard: 8,
        max_sprites: 128,
        max_particles: 256,
        ..Default::default()
    }
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn luma(c: [u8; 3]) -> u32 {
    c[0] as u32 + c[1] as u32 + c[2] as u32
}

fn block(h: &mut Headless, w: u32, hgt: u32, rgb: [u8; 3]) -> Sprite {
    let pixels: Vec<u8> = (0..w * hgt).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    h.renderer.sprite_from_rgba(w, hgt, &pixels, (0, 0))
}

#[test]
fn disabled_fog_skips_pass_at_zero_ms_and_is_bit_identical() {
    let mut h = Headless::new(small(), 1).unwrap();
    let bg = block(&mut h, 112, 64, [180, 120, 60]);
    let mut fog_map = FogMap::new(Vec2::ZERO, 8.0);
    fog_map.reveal_circle(Vec2::new(24.0, 24.0), 16.0);

    // Baseline without calling any fog APIs.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        f.sprite(bg, Vec2::new(-8.0, -8.0)).layer(1);
    }
    h.render();
    let baseline = h.renderer.read_final();

    // Fog still disabled, even with viewers, a FogMap, and GPU timings on.
    h.renderer.settings.gpu_timings = true;
    for _ in 0..4 {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        f.sprite(bg, Vec2::new(-8.0, -8.0)).layer(1);
        f.fog_viewer(FogViewer::circle(Vec2::new(24.0, 24.0), 30.0));
        f.fog_map(&fog_map);
        drop(f);
        h.render();
    }
    h.renderer.flush_gpu_times();
    let after = h.renderer.read_final();
    assert_eq!(after.2, baseline.2, "disabled fog must leave final output bit-identical");
    assert_eq!(h.renderer.fog_map_uploads(), 0, "disabled fog must not upload FogMap");

    let names: Vec<&str> = h.renderer.gpu_times.passes().iter().map(|p| p.name).collect();
    let water_idx = names.iter().position(|&n| n == "water").expect("water pass row");
    let fog_idx = names.iter().position(|&n| n == "fog").expect("fog pass row");
    let bloom_idx = names.iter().position(|&n| n == "bloom").expect("bloom pass row");
    assert_eq!(fog_idx, water_idx + 1, "fog row immediately follows water: {names:?}");
    assert_eq!(bloom_idx, fog_idx + 1, "bloom row immediately follows fog: {names:?}");
    if h.renderer.gpu_times.supported() {
        assert_eq!(h.renderer.gpu_times.passes()[fog_idx].mean_ms, 0.0, "disabled fog must skip at 0.000 ms");
        assert_eq!(h.renderer.gpu_times.passes().iter().find(|p| p.name == "sdf").unwrap().mean_ms, 0.0);
    }
}

#[test]
fn circle_viewer_auto_runs_sdf_occludes_behind_wall_shows_wall_face_and_blocks_bloom_leak() {
    let mut h = Headless::new(small(), 1).unwrap();
    // Explicitly keep lighting OFF to prove Renderer::sdf_read() auto-enables Pass 2 sdf for fog.
    h.renderer.settings.lighting = false;
    h.renderer.settings.fog = FogSettings::on();
    h.renderer.settings.fog.penetration = 8.0;
    h.renderer.settings.fog.soft_edge = 2.0;

    let bg = block(&mut h, 112, 64, [200, 180, 160]);
    // 6-pixel-thick solid occluder wall spanning the full height + guard band at x = 44..50.
    let wall = block(&mut h, 6, 64, [220, 90, 70]);
    let lamp = block(&mut h, 6, 6, [255, 255, 255]);

    let draw_scene = |h: &mut Headless, with_lamp: bool| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0)); // view covers world (0,0)..(96,48)
        f.sprite(bg, Vec2::new(-8.0, -8.0)).layer(1);
        f.sprite(wall, Vec2::new(44.0, -8.0)).layer(5).casts_shadow();
        if with_lamp {
            // Bright emissive sprite hidden 2 pixels behind the wall.
            f.sprite(lamp, Vec2::new(52.0, 21.0)).layer(6).unlit().emissive(4.0);
        }
        f.fog_viewer(FogViewer::circle(Vec2::new(24.0, 24.0), 48.0));
        drop(f);
        h.render();
        h.renderer.read_final()
    };

    // 1. Open area visible, wall front face visible via penetration, behind wall occluded.
    let img = draw_scene(&mut h, false);
    let open = px(&img, 30, 24);
    let wall_front = px(&img, 45, 24);
    let behind_wall = px(&img, 58, 24);
    assert!(open[0] > 180 && open[1] > 160 && open[2] > 140, "open area should be clearly visible: {open:?}");
    assert!(wall_front[0] > 180 && wall_front[1] < 130, "wall front face should be visible via penetration: {wall_front:?}");
    assert!(
        luma(behind_wall) < 130 && luma(behind_wall) * 3 < luma(open),
        "behind wall must be occluded in unexplored fog: {behind_wall:?} vs {open:?}"
    );

    // 2. Setting penetration = 0.0 hides the solid wall face itself.
    h.renderer.settings.fog.penetration = 0.0;
    let img_no_pen = draw_scene(&mut h, false);
    let wall_no_pen = px(&img_no_pen, 45, 24);
    assert!(luma(wall_no_pen) * 2 < luma(wall_front), "penetration=0 must hide solid wall face: {wall_no_pen:?} vs {wall_front:?}");

    // 3. Bloom leak check: Pass 9d runs BEFORE Pass 11a bloom, so a bright emissive sprite hidden
    // behind the wall does not leak a bloom halo onto the dark visible floor on the viewer's side.
    let dark_bg = block(&mut h, 112, 64, [0, 0, 0]);
    h.renderer.settings.fog.penetration = 2.0;
    h.renderer.settings.fog.unexplored_color = Color::BLACK;
    h.renderer.settings.bloom = 2.0;
    h.renderer.settings.bloom_threshold = 0.5;

    let render_bloom_check = |h: &mut Headless, with_lamp: bool| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        f.sprite(dark_bg, Vec2::new(-8.0, -8.0)).layer(1);
        f.sprite(wall, Vec2::new(44.0, -8.0)).layer(5).casts_shadow();
        if with_lamp {
            f.sprite(lamp, Vec2::new(51.0, 21.0)).layer(6).unlit().emissive(4.0);
        }
        f.fog_viewer(FogViewer::circle(Vec2::new(24.0, 24.0), 48.0));
        drop(f);
        h.render();
        h.renderer.read_final()
    };

    let without_hidden = render_bloom_check(&mut h, false);
    let with_hidden = render_bloom_check(&mut h, true);
    let visible_side_without = px(&without_hidden, 41, 24);
    let visible_side_with = px(&with_hidden, 41, 24);
    assert_eq!(
        visible_side_with, visible_side_without,
        "hidden emissive sprite must not leak bloom across wall: {visible_side_with:?} vs {visible_side_without:?}"
    );
}

#[test]
fn cone_viewer_reveals_only_inside_its_cone_angle() {
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.fog = FogSettings::on();
    h.renderer.settings.fog.soft_edge = 2.0;
    let bg = block(&mut h, 112, 64, [220, 200, 180]);

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        f.sprite(bg, Vec2::new(-8.0, -8.0)).layer(1);
        // Looking strictly right (+X) with narrow half-angle (~23 degrees).
        f.fog_viewer(FogViewer::cone(Vec2::new(48.0, 24.0), 36.0, Vec2::X, 0.4));
    }
    h.render();
    let img = h.renderer.read_final();

    let ahead = px(&img, 68, 24);
    let behind = px(&img, 28, 24);
    let above = px(&img, 48, 8);
    let below = px(&img, 48, 40);

    assert!(ahead[0] > 200, "inside cone ahead should be fully visible: {ahead:?}");
    assert!(luma(behind) * 3 < luma(ahead), "behind cone must be unexplored: {behind:?}");
    assert!(luma(above) * 3 < luma(ahead), "above cone must be unexplored: {above:?}");
    assert!(luma(below) * 3 < luma(ahead), "below cone must be unexplored: {below:?}");
}

#[test]
fn fog_map_shows_three_shades_dirty_tracks_uploads_and_buffer_view_fog_matches() {
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.fog = FogSettings::on();
    h.renderer.settings.fog.soft_edge = 0.0;
    let bg = block(&mut h, 112, 64, [240, 200, 80]);

    let mut fog_map = FogMap::new(Vec2::ZERO, 8.0);
    // Explore a region covering both the live viewer (20, 24) and an explored-only spot (48, 24).
    fog_map.reveal_circle(Vec2::new(34.0, 24.0), 22.0);

    let draw = |h: &mut Headless, map: &FogMap| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        f.sprite(bg, Vec2::new(-8.0, -8.0)).layer(1);
        f.fog_viewer(FogViewer::circle(Vec2::new(20.0, 24.0), 12.0));
        f.fog_map(map);
        drop(f);
        h.render();
    };

    // First frame uploads the FogMap once.
    draw(&mut h, &fog_map);
    assert_eq!(h.renderer.fog_map_uploads(), 1);

    let img = h.renderer.read_final();
    let visible = px(&img, 20, 24);
    let explored = px(&img, 48, 24);
    let unexplored = px(&img, 84, 24);

    assert!(visible[0] > 220 && visible[1] > 180, "live visible pixel should keep full colour: {visible:?}");
    assert!(
        luma(explored) > luma(unexplored) + 40,
        "explored pixel should be brighter than unexplored: {explored:?} vs {unexplored:?}"
    );
    assert!(
        luma(visible) > luma(explored) + 120,
        "live visible pixel should be brighter than explored-dim: {visible:?} vs {explored:?}"
    );
    // Explored-dim should also be more desaturated (smaller R-B spread than live yellow).
    assert!(
        (visible[0] - visible[2]) > (explored[0].abs_diff(explored[2])) + 40,
        "explored should be desaturated: {explored:?} vs {visible:?}"
    );

    // BufferView::Fog reports 0 / ~128 (~0.5) / 255 (1.0) grayscale via read_buffer and live view.
    let mask = h.renderer.read_buffer(BufferView::Fog);
    let m_vis = px(&mask, 20, 24);
    let m_exp = px(&mask, 48, 24);
    let m_unexp = px(&mask, 84, 24);
    assert_eq!(m_vis, [255, 255, 255], "visible mask should be 1.0 (255)");
    assert!(
        m_exp[0].abs_diff(128) <= 2 && m_exp[0] == m_exp[1] && m_exp[1] == m_exp[2],
        "explored mask should be ~0.5 (~128): {m_exp:?}"
    );
    assert_eq!(m_unexp, [0, 0, 0], "unexplored mask should be 0.0 (0)");

    // Static frames with unchanged FogMap must NOT re-upload the texture.
    draw(&mut h, &fog_map);
    draw(&mut h, &fog_map);
    assert_eq!(h.renderer.fog_map_uploads(), 1, "static frames must skip redundant FogMap uploads");

    // Live BufferView::Fog matches read_buffer(BufferView::Fog).
    h.renderer.settings.buffer_view = BufferView::Fog;
    draw(&mut h, &fog_map);
    assert_eq!(h.renderer.read_final().2, h.renderer.read_buffer(BufferView::Fog).2);
    assert_eq!(h.renderer.fog_map_uploads(), 1);

    // Mutating FogMap increments generation and triggers exactly one upload.
    fog_map.reveal_circle(Vec2::new(84.0, 24.0), 8.0);
    h.renderer.settings.buffer_view = BufferView::Off;
    draw(&mut h, &fog_map);
    assert_eq!(h.renderer.fog_map_uploads(), 2, "mutated FogMap must trigger one upload");
    let m_now_exp = px(&h.renderer.read_buffer(BufferView::Fog), 84, 24);
    assert!(m_now_exp[0].abs_diff(128) <= 2, "newly explored cell should show ~0.5 mask: {m_now_exp:?}");

    // Turning fog off makes BufferView::Fog pure black (not stale mask).
    h.renderer.settings.fog.enabled = false;
    draw(&mut h, &fog_map);
    let off_mask = h.renderer.read_buffer(BufferView::Fog);
    assert!(off_mask.2.as_chunks::<4>().0.iter().all(|p| *p == [0, 0, 0, 255]), "BufferView::Fog must be black when fog is off");
}

#[test]
fn excess_fog_viewers_drop_cleanly_and_count_in_dropped() {
    let mut h = Headless::new(small(), 1).unwrap();
    {
        let mut f = h.renderer.begin_frame();
        for i in 0..(MAX_FOG_VIEWERS + 3) {
            f.fog_viewer(FogViewer::circle(Vec2::new(i as f32 * 4.0, 12.0), 16.0));
        }
        assert_eq!(f.fog_viewer_count(), MAX_FOG_VIEWERS);
    }
    h.render();
    assert_eq!(h.renderer.dropped(), 3);
}

#[test]
fn fog_tuning_json_round_trips_and_fog_shader_hot_reloads() {
    let dir = std::env::temp_dir().join(format!("voidlith-fog-t4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let tuning_path = dir.join("fog_tuning.json");
    std::fs::write(
        &tuning_path,
        r##"{
  "settings": {
    "fog.enabled": true,
    "fog.unexplored_color": "#101820",
    "fog.explored_tint": "#405060",
    "fog.explored_desaturate": 0.4,
    "fog.penetration": 12.5,
    "fog.soft_edge": 6.0
  }
}"##,
    )
    .unwrap();

    thread_local! {
        static TUNING_FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }
    TUNING_FILE.with(|p| *p.borrow_mut() = Some(tuning_path.clone()));

    #[derive(Clone)]
    struct FogGame;
    impl FogGame {
        fn init(ctx: &mut Ctx) -> Self {
            if let Some(p) = TUNING_FILE.with(|f| f.borrow().clone()) {
                ctx.load_tuning(p);
            }
            FogGame
        }
    }

    impl Game for FogGame {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }

    let mut cfg = Config::new("fog tuning");
    cfg.gfx = small();
    let mut hg = HeadlessGame::new(&cfg, 1, FogGame::init).unwrap();
    hg.step();
    assert!(hg.engine.tuning.errors().is_empty(), "{:?}", hg.engine.tuning.errors());
    let f = hg.engine.renderer.settings.fog;
    assert!(f.enabled);
    assert_eq!(f.unexplored_color.to_rgb8(), [0x10, 0x18, 0x20]);
    assert_eq!(f.explored_tint.to_rgb8(), [0x40, 0x50, 0x60]);
    assert_eq!(f.explored_desaturate, 0.4);
    assert_eq!(f.penetration, 12.5);
    assert_eq!(f.soft_edge, 6.0);

    // Hot-reload test for shaders/fog.wgsl.
    let shader_dir = dir.join("shaders");
    std::fs::create_dir_all(&shader_dir).unwrap();
    let src_shaders = Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders");
    for entry in std::fs::read_dir(&src_shaders).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), shader_dir.join(entry.file_name())).unwrap();
    }

    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.fog = FogSettings::on();
    h.renderer.set_engine_shader_dir(Some(shader_dir.clone()));
    let bg = block(&mut h, 112, 64, [200, 200, 200]);

    let sample_center = |h: &mut Headless| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 24.0));
        f.sprite(bg, Vec2::new(-8.0, -8.0)).layer(1);
        drop(f);
        h.render();
        px(&h.renderer.read_final(), 48, 24)
    };

    let before = sample_center(&mut h);
    assert!(luma(before) < 120, "unexplored center should be dark before edit: {before:?}");

    // Edit fog.wgsl to force solid green output and verify hot reload succeeds cleanly.
    let fog_path = shader_dir.join("fog.wgsl");
    let text = std::fs::read_to_string(&fog_path).unwrap();
    let needle = "out.lit = vec4f(mix(base, cur, vis), 1.0);";
    assert!(text.contains(needle), "fog.wgsl should contain output assignment");
    std::fs::write(&fog_path, text.replacen(needle, "out.lit = vec4f(0.0, 1.0, 0.0, 1.0);", 1)).unwrap();

    let reload = h.renderer.reload_shaders();
    assert!(reload.errors.is_empty(), "{:?}", reload.errors);
    assert!(reload.reloaded.iter().any(|p| p.ends_with("fog.wgsl")), "{:?}", reload.reloaded);
    assert_eq!(sample_center(&mut h), [0, 255, 0], "reloaded fog.wgsl should draw immediately");

    let _ = std::fs::remove_dir_all(&dir);
}
