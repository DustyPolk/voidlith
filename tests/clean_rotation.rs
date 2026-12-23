//! Clean Rotation (`CleanEdge` exact-texel reconstruction) for transformed sprites.

use voidlith::world::cycles::Cycle;
use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::gfx::translucent::Blend;
use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

const W: u32 = 96;
const H: u32 = 64;

fn renderer() -> Headless {
    let cfg = GfxConfig {
        virtual_size: (W, H),
        guard: 8,
        max_sprites: 128,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

fn at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> u32 {
    let i = ((y * img.0 + x) * 4) as usize;
    (img.2[i] as u32) << 16 | (img.2[i + 1] as u32) << 8 | img.2[i + 2] as u32
}

fn rgb(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn shot(h: &mut Headless, draw: impl FnOnce(&mut Frame)) -> (u32, u32, Vec<u8>) {
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    draw(&mut f);
    drop(f);
    h.render();
    h.renderer.read_final()
}

fn transitions(img: &(u32, u32, Vec<u8>)) -> u32 {
    let mut t = 0u32;
    for y in 0..H {
        for x in 1..W {
            if (at(img, x, y) != 0) != (at(img, x - 1, y) != 0) {
                t += 1;
            }
        }
    }
    for x in 0..W {
        for y in 1..H {
            if (at(img, x, y) != 0) != (at(img, x, y - 1) != 0) {
                t += 1;
            }
        }
    }
    t
}

/// Counts 8-connected components of pixels matching `pred`.
fn components_8(img: &(u32, u32, Vec<u8>), pred: impl Fn(u32) -> bool) -> (usize, usize) {
    let (w, h) = (img.0 as i32, img.1 as i32);
    let mut visited = vec![false; (w * h) as usize];
    let mut count = 0usize;
    let mut pixels = 0usize;
    let mut q = VecDeque::new();
    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) as usize;
            if visited[idx] || !pred(at(img, x as u32, y as u32)) {
                continue;
            }
            count += 1;
            visited[idx] = true;
            q.push_back((x, y));
            while let Some((cx, cy)) = q.pop_front() {
                pixels += 1;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let (nx, ny) = (cx + dx, cy + dy);
                        if nx < 0 || ny < 0 || nx >= w || ny >= h {
                            continue;
                        }
                        let ni = (ny * w + nx) as usize;
                        if !visited[ni] && pred(at(img, nx as u32, ny as u32)) {
                            visited[ni] = true;
                            q.push_back((nx, ny));
                        }
                    }
                }
            }
        }
    }
    (count, pixels)
}

/// 16x16 diamond with a 45-degree outer silhouette and two-tone interior.
const DIAMOND: [&str; 16] = [
    ".......OO.......",
    "......ORRO......",
    ".....ORRRO......",
    "....ORRRRRO.....",
    "...ORRRRRRRO....",
    "..ORRRGGGRRRO...",
    ".ORRRGGGGGRRRO..",
    "ORRRGGGGGGGRRRO.",
    "ORRRGGGGGGGRRRO.",
    ".ORRRGGGGGRRRO..",
    "..ORRRGGGRRRO...",
    "...ORRRRRRRO....",
    "....ORRRRRO.....",
    ".....ORRRO......",
    "......ORRO......",
    ".......OO.......",
];
const DIAMOND_LEGEND: [(char, u32); 3] = [('O', 0x202030), ('R', 0xd83838), ('G', 0x40c858)];

/// 16x10 wedge whose top edge is an exact 2:1 shallow slope (1 row up per 2 columns right).
const WEDGE_2_1: [&str; 10] = [
    "..............BB",
    "............BBBB",
    "..........BBBBBB",
    "........BBBBBBBB",
    "......BBBBBBBBBB",
    "....BBBBBBBBBBBB",
    "..BBBBBBBBBBBBBB",
    "BBBBBBBBBBBBBBBB",
    "BBBBBBBBBBBBBBBB",
    "BBBBBBBBBBBBBBBB",
];
const WEDGE_LEGEND: [(char, u32); 1] = [('B', 0x4890e8)];

/// 16x16 sprite containing a single 1-pixel 45-degree diagonal stroke (sword blade).
const THIN_STROKE: [&str; 16] = [
    "................",
    ".W..............",
    "..W.............",
    "...W............",
    "....W...........",
    ".....W..........",
    "......W.........",
    ".......W........",
    "........W.......",
    ".........W......",
    "..........W.....",
    "...........W....",
    "............W...",
    ".............W..",
    "..............W.",
    "................",
];
const STROKE_LEGEND: [(char, u32); 1] = [('W', 0xe8e8f0)];

#[test]
fn default_off_preserves_nearest_neighbor_and_global_or_per_sprite_toggles_clean_rotation() {
    let mut h = renderer();
    assert!(!h.renderer.settings.clean_rotation, "clean_rotation defaults to false");

    let spr = h.renderer.sprite_from_rows(&DIAMOND, &DIAMOND_LEGEND, (8, 8));
    let angle = 26.0f32.to_radians();
    let pos = Vec2::new(48.0, 32.0);

    let default_img = shot(&mut h, |f| {
        f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0);
    });
    let explicit_off = shot(&mut h, |f| {
        f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0).clean_rotation(false);
    });
    assert_eq!(default_img.2, explicit_off.2, "default off is bit-identical to explicit clean_rotation(false)");

    let per_sprite_on = shot(&mut h, |f| {
        f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0).clean_rotation(true);
    });
    assert_ne!(default_img.2, per_sprite_on.2, "Clean Rotation visibly reconstructs rotated diagonals");

    h.renderer.settings.clean_rotation = true;
    let global_on = shot(&mut h, |f| {
        f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0);
    });
    assert_eq!(global_on.2, per_sprite_on.2, "global clean_rotation=true matches per-sprite clean_rotation(true)");

    let per_sprite_off = shot(&mut h, |f| {
        f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0).clean_rotation(false);
    });
    assert_eq!(per_sprite_off.2, default_img.2, "per-sprite clean_rotation(false) overrides global true");
}

#[test]
fn clean_rotation_preserves_strict_palette_discipline_and_smooths_45_and_2_to_1_slopes() {
    let mut h = renderer();
    let diamond = h.renderer.sprite_from_rows(&DIAMOND, &DIAMOND_LEGEND, (8, 8));
    let wedge = h.renderer.sprite_from_rows(&WEDGE_2_1, &WEDGE_LEGEND, (8, 5));
    let allowed: HashSet<u32> = DIAMOND_LEGEND.iter().map(|l| l.1).chain([0]).collect();

    let pos = Vec2::new(48.0, 32.0);
    let nn_45 = shot(&mut h, |f| {
        f.sprite(diamond, pos).unlit().rotate(std::f32::consts::FRAC_PI_4).scale(2.0, 2.0).clean_rotation(false);
    });
    let clean_45 = shot(&mut h, |f| {
        f.sprite(diamond, pos).unlit().rotate(std::f32::consts::FRAC_PI_4).scale(2.0, 2.0).clean_rotation(true);
    });

    let mut clean_drawn = 0u32;
    for y in 0..H {
        for x in 0..W {
            let c = at(&clean_45, x, y);
            assert!(allowed.contains(&c), "off-palette colour {c:06x} at ({x},{y}) breaks Rule R2");
            clean_drawn += (c != 0) as u32;
        }
    }
    assert!(clean_drawn > 200, "rotated scaled diamond drew {clean_drawn} pixels");
    assert!(
        transitions(&clean_45) < transitions(&nn_45),
        "Clean Rotation smooths 45-deg edges: clean={} vs nn={}",
        transitions(&clean_45),
        transitions(&nn_45)
    );

    // Rotate 2:1 wedge clockwise by atan(0.5) ~= 26.565 deg so the 2:1 slope becomes horizontal.
    let slope_angle = (0.5f32).atan();
    let nn_21 = shot(&mut h, |f| {
        f.sprite(wedge, pos).unlit().rotate(slope_angle).scale(2.0, 2.0).clean_rotation(false);
    });
    let clean_21 = shot(&mut h, |f| {
        f.sprite(wedge, pos).unlit().rotate(slope_angle).scale(2.0, 2.0).clean_rotation(true);
    });
    for y in 0..H {
        for x in 0..W {
            let c = at(&clean_21, x, y);
            assert!(c == 0 || c == 0x4890e8, "2:1 wedge off-palette colour {c:06x} at ({x},{y})");
        }
    }
    assert!(
        transitions(&clean_21) < transitions(&nn_21),
        "Clean Rotation smooths 2:1 slopes: clean={} vs nn={}",
        transitions(&clean_21),
        transitions(&nn_21)
    );
}

#[test]
fn thin_one_pixel_diagonal_stroke_stays_unbroken_and_never_bleeds_atlas_neighbours() {
    let mut h = renderer();
    // Pack bright neon neighbours directly around the target sprites on the same atlas page.
    let neon_magenta = [0xffu8, 0x00, 0xff, 0xff].repeat(16 * 16);
    let neon_cyan = [0x00u8, 0xff, 0xff, 0xff].repeat(16 * 16);
    let _n1 = h.renderer.add_sprite(16, 16, &neon_magenta, None, (0, 0)).unwrap();
    let stroke = h.renderer.sprite_from_rows(&THIN_STROKE, &STROKE_LEGEND, (8, 8));
    let _n2 = h.renderer.add_sprite(16, 16, &neon_cyan, None, (0, 0)).unwrap();
    // Solid border-touching red sprite right next to neon neighbours.
    let solid_red = [0xd0u8, 0x20, 0x20, 0xff].repeat(16 * 16);
    let border_spr = h.renderer.add_sprite(16, 16, &solid_red, None, (8, 8)).unwrap();
    let _n3 = h.renderer.add_sprite(16, 16, &neon_magenta, None, (0, 0)).unwrap();

    h.renderer.settings.clean_rotation = true;
    let pos = Vec2::new(48.0, 32.0);

    for deg in [15.0f32, 22.5, 30.0, 45.0, 60.0] {
        let img = shot(&mut h, |f| {
            f.sprite(stroke, pos).unlit().rotate(deg.to_radians());
        });
        for y in 0..H {
            for x in 0..W {
                let c = at(&img, x, y);
                assert!(c == 0 || c == 0xe8e8f0, "angle {deg}: unexpected colour {c:06x} at ({x},{y}) (bleed or blend)");
            }
        }
        let (comps, count) = components_8(&img, |c| c == 0xe8e8f0);
        assert_eq!(comps, 1, "angle {deg}: 1px diagonal stroke must stay one unbroken component (got {comps} components, {count} px)");
        assert!(count >= 12, "angle {deg}: 1px diagonal stroke lost too many pixels ({count})");
    }

    // Also verify zero bleed on a border-touching sprite rotated + flipped.
    for (fx, fy) in [(false, false), (true, false), (false, true), (true, true)] {
        let img = shot(&mut h, |f| {
            f.sprite(border_spr, pos).unlit().flip_x(fx).flip_y(fy).rotate(27.0f32.to_radians()).scale(2.0, 2.0);
        });
        for y in 0..H {
            for x in 0..W {
                let c = at(&img, x, y);
                assert!(c == 0 || c == 0xd02020, "flip=({fx},{fy}): bleed or off-palette {c:06x} at ({x},{y})");
            }
        }
    }
}

#[test]
fn axis_aligned_quarter_turns_are_bit_identical_with_clean_rotation_on_or_off() {
    let mut h = renderer();
    let spr = h.renderer.sprite_from_rows(&DIAMOND, &DIAMOND_LEGEND, (8, 8));
    let pos = Vec2::new(48.0, 32.0);

    for turns in 0..4 {
        let off = shot(&mut h, |f| {
            f.sprite(spr, pos).unlit().rot90(turns).clean_rotation(false);
        });
        let on = shot(&mut h, |f| {
            f.sprite(spr, pos).unlit().rot90(turns).clean_rotation(true);
        });
        assert_eq!(off.2, on.2, "rot90({turns}) must be bit-identical with Clean Rotation on or off");

        let angle = turns as f32 * std::f32::consts::FRAC_PI_2;
        let r_off = shot(&mut h, |f| {
            f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0).flip_x(turns % 2 == 1).clean_rotation(false);
        });
        let r_on = shot(&mut h, |f| {
            f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0).flip_x(turns % 2 == 1).clean_rotation(true);
        });
        assert_eq!(r_off.2, r_on.2, "rotate({turns}*90deg) + scale + flip must bypass CleanEdge bit-identically");
    }
}

#[test]
fn rotated_aux_normals_outlines_silhouettes_translucency_swaps_and_cycles_align_with_clean_rotation() {
    let mut h = renderer();
    h.renderer.settings.clean_rotation = true;
    let angle = 28.0f32.to_radians();
    let pos = Vec2::new(48.0, 32.0);

    // 1. Rotated aux_atlas normals + lighting stay aligned with CleanEdge silhouette.
    let mut px_data = vec![0u8; 16 * 16 * 4];
    let mut aux_data = vec![0u8; 16 * 16 * 4];
    for (y, row) in DIAMOND.iter().enumerate() {
        for (x, ch) in row.bytes().enumerate() {
            let i = (y * 16 + x) * 4;
            if let Some((_, hex)) = DIAMOND_LEGEND.iter().find(|l| l.0 as u8 == ch) {
                px_data[i..i + 4].copy_from_slice(&[((hex >> 16) & 0xff) as u8, ((hex >> 8) & 0xff) as u8, (hex & 0xff) as u8, 255]);
                // Strong right-pointing normal (230, 128) on every opaque texel so it differs from flat sky (128, 128).
                aux_data[i..i + 4].copy_from_slice(&[230, 128, 0, 0]);
            }
        }
    }
    let lit_diamond = h.renderer.add_sprite(16, 16, &px_data, Some(&aux_data), (8, 8)).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.2, 0.2, 0.2);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(lit_diamond, pos).layer(10).rotate(angle).scale(2.0, 2.0);
        f.light(Light::point(Vec2::new(80.0, 32.0), 160.0).intensity(1.5).shadow(Shadow::None));
    }
    h.render();
    let albedo = h.renderer.read_buffer(BufferView::Albedo);
    let normals = h.renderer.read_buffer(BufferView::Normal);
    let mut matched_normals = 0u32;
    for y in 0..H {
        for x in 0..W {
            let has_albedo = at(&albedo, x, y) != 0;
            let n = rgb(&normals, x, y);
            let rotated_normal = (n[0] as i32 - 128).abs() > 20 || (n[1] as i32 - 128).abs() > 20;
            assert_eq!(has_albedo, rotated_normal, "aux normal must align with CleanEdge albedo at ({x},{y}): n={n:?}");
            matched_normals += has_albedo as u32;
        }
    }
    assert!(matched_normals > 200, "rotated aux normal sprite drew {matched_normals} pixels");
    h.renderer.settings.lighting = false;

    // 2. Outer and inner outlines wrap the exact CleanEdge silhouette.
    let spr = h.renderer.sprite_from_rows(&DIAMOND, &DIAMOND_LEGEND, (8, 8));
    let base = shot(&mut h, |f| {
        f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0);
    });
    let outer = shot(&mut h, |f| {
        f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0).outline(Color::hex(0xff0000));
    });
    let inner = shot(&mut h, |f| {
        f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0).outline_inner(Color::hex(0xffff00));
    });
    for y in 1..H - 1 {
        for x in 1..W - 1 {
            let solid = |px, py| at(&base, px, py) != 0;
            let beside_solid = solid(x + 1, y) || solid(x - 1, y) || solid(x, y + 1) || solid(x, y - 1);
            let beside_clear = !solid(x + 1, y) || !solid(x - 1, y) || !solid(x, y + 1) || !solid(x, y - 1);
            assert_eq!(at(&outer, x, y) == 0xff0000, !solid(x, y) && beside_solid, "outer outline mismatch at ({x},{y})");
            assert_eq!(at(&inner, x, y) == 0xffff00, solid(x, y) && beside_clear, "inner outline mismatch at ({x},{y})");
        }
    }

    // 3. Silhouette behind a nearer wall matches the exact CleanEdge silhouette.
    let wall_px = [0x40u8, 0x40, 0x40, 0xff].repeat(W as usize * H as usize);
    let wall = h.renderer.add_sprite(W, H, &wall_px, None, (0, 0)).unwrap();
    let sil = shot(&mut h, |f| {
        f.sprite(wall, Vec2::ZERO).layer(20).unlit();
        f.sprite(spr, pos).layer(10).unlit().rotate(angle).scale(2.0, 2.0).silhouette(Color::hex(0x00ffff));
    });
    for y in 0..H {
        for x in 0..W {
            assert_eq!(at(&sil, x, y) == 0x00ffff, at(&base, x, y) != 0, "silhouette mismatch at ({x},{y})");
        }
    }

    // 4. Translucent soft-alpha rotated sprite reconstructs with Clean Rotation.
    let mut soft_px = px_data.clone();
    for chunk in soft_px.chunks_exact_mut(4) {
        if chunk[3] > 0 {
            chunk[3] = 140;
        }
    }
    let soft_spr = h.renderer.add_sprite(16, 16, &soft_px, None, (8, 8)).unwrap();
    let trans_off = shot(&mut h, |f| {
        f.sprite(soft_spr, pos).unlit().translucent(Blend::Alpha).rotate(angle).scale(2.0, 2.0).clean_rotation(false);
    });
    let trans_on = shot(&mut h, |f| {
        f.sprite(soft_spr, pos).unlit().translucent(Blend::Alpha).rotate(angle).scale(2.0, 2.0).clean_rotation(true);
    });
    assert_ne!(trans_off.2, trans_on.2, "translucent rotated sprite uses Clean Rotation");

    // 5. Palette swap follows the exact CleanEdge reconstructed texels.
    let swap = h.renderer.add_swap_set(&[(0xd83838, 0xf0e030)]).unwrap();
    let swapped = shot(&mut h, |f| {
        f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0).swap(swap);
    });
    for y in 0..H {
        for x in 0..W {
            let b = at(&base, x, y);
            let s = at(&swapped, x, y);
            let want = if b == 0xd83838 { 0xf0e030 } else { b };
            assert_eq!(s, want, "palette swap mismatch at ({x},{y})");
        }
    }

    // 6. Colour cycle follows the exact CleanEdge reconstructed texels.
    let pal = Palette::from_hex(&[0x000000, 0x202030, 0xd83838, 0x30d8f0, 0x40c858]).with_ramps(&[&[0xd83838, 0x30d8f0]]);
    h.renderer.set_palette(Some(pal));
    h.renderer.settings.dither = 0.0;
    h.renderer.settings.cycles = vec![Cycle::new(0, 60.0)];
    h.renderer.set_time(0, 0.0, 60.0);
    let cyc0 = shot(&mut h, |f| {
        f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0);
    });
    h.renderer.set_time(1, 0.0, 60.0);
    let cyc1 = shot(&mut h, |f| {
        f.sprite(spr, pos).unlit().rotate(angle).scale(2.0, 2.0);
    });
    for y in 0..H {
        for x in 0..W {
            let b = at(&base, x, y);
            assert_eq!(at(&cyc0, x, y), b, "cycle tick 0 mismatch at ({x},{y})");
            let want1 = if b == 0xd83838 { 0x30d8f0 } else { b };
            assert_eq!(at(&cyc1, x, y), want1, "cycle tick 1 mismatch at ({x},{y})");
        }
    }
    h.renderer.settings.cycles.clear();

    // 7. Rotated palette_mask follows global Clean Rotation.
    let pal_default = Palette::from_hex(&[0x000000, 0x909090]);
    let pal_alt = Palette::from_hex(&[0x000000, 0x20b0ff]);
    h.renderer.set_palette(Some(pal_default));
    let alt_id = h.renderer.register_palette(pal_alt).unwrap();
    let bg_px = [0x90u8, 0x90, 0x90, 0xff].repeat(W as usize * H as usize);
    let bg = h.renderer.add_sprite(W, H, &bg_px, None, (0, 0)).unwrap();
    let mask_clean = shot(&mut h, |f| {
        f.sprite(bg, Vec2::ZERO).unlit();
        f.palette_mask(spr, pos, alt_id).rotate(angle).scale(2.0, 2.0);
    });
    for y in 0..H {
        for x in 0..W {
            assert_eq!(
                at(&mask_clean, x, y) == 0x20b0ff,
                at(&base, x, y) != 0,
                "rotated palette_mask must match CleanEdge silhouette at ({x},{y})"
            );
        }
    }
}

#[test]
fn tuning_json_round_trips_clean_rotation_and_shader_hot_reload_recompiles_cleanly() {
    thread_local! {
        static TUNING_PATH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }
    #[derive(Clone)]
    struct Dummy;
    impl Dummy {
        fn init(ctx: &mut Ctx) -> Self {
            if let Some(p) = TUNING_PATH.with(|f| f.borrow().clone()) {
                ctx.load_tuning(p);
            }
            Dummy
        }
    }

    impl Game for Dummy {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("clean_rotation_tuning");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let json_path = dir.join("tuning.json");
    std::fs::write(&json_path, r#"{"settings": {"clean_rotation": true}}"#).unwrap();

    TUNING_PATH.with(|f| *f.borrow_mut() = Some(json_path.clone()));
    let mut cfg = Config::new("clean_rotation_tuning");
    cfg.gfx = GfxConfig {
        virtual_size: (320, 180),
        max_particles: 64,
        ..Default::default()
    };
    let mut g = HeadlessGame::new(&cfg, 4, Dummy::init).unwrap();
    g.step();
    assert!(g.engine.renderer.settings.clean_rotation, "tuning JSON sets clean_rotation=true");
    assert!(g.engine.tuning.errors().is_empty(), "tuning errors: {:?}", g.engine.tuning.errors());

    #[cfg(feature = "debug-overlay")]
    {
        g.engine.set_tune_panel(true);
        g.step();
        let click = |g: &mut HeadlessGame<Dummy>, key: &str| {
            let at = g.engine.tune_widget_rect(key).unwrap_or_else(|| panic!("panel drew no {key}")).centre();
            g.engine.input.mouse_window = at;
            g.engine.input.set_mouse_button(MouseButton::Left, true);
            g.step();
            g.engine.input.set_mouse_button(MouseButton::Left, false);
            g.step();
        };
        click(&mut g, "sprites");
        click(&mut g, "clean_rotation");
        assert!(!g.engine.renderer.settings.clean_rotation, "panel toggled clean_rotation off");
        click(&mut g, "clean_rotation");
        assert!(g.engine.renderer.settings.clean_rotation, "panel toggled clean_rotation back on");
        click(&mut g, "save");
        let saved = std::fs::read_to_string(&json_path).unwrap();
        assert!(saved.contains("\"clean_rotation\": true"), "saved JSON keeps clean_rotation: {saved}");

        // Reload in a fresh game instance to confirm full JSON round-trip.
        let mut g2 = HeadlessGame::new(&cfg, 4, Dummy::init).unwrap();
        g2.step();
        assert!(g2.engine.renderer.settings.clean_rotation, "reloaded JSON restores clean_rotation=true");
    }

    // Engine shader hot-reload recompiles sprite.wgsl cleanly via engine.hot_reload.enabled = true.
    let shader_dir = dir.join("shaders");
    std::fs::create_dir_all(&shader_dir).unwrap();
    let src_shaders = Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders");
    for entry in std::fs::read_dir(&src_shaders).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), shader_dir.join(entry.file_name())).unwrap();
    }
    g.engine.renderer.set_engine_shader_dir(Some(shader_dir.clone()));
    g.engine.hot_reload.enabled = true;
    // Initial reload_shaders syncs stamps without rebuilding identical files.
    let sync = g.engine.renderer.reload_shaders();
    assert!(sync.errors.is_empty(), "initial sync errors: {:?}", sync.errors);

    let sprite_path = shader_dir.join("sprite.wgsl");
    let text = std::fs::read_to_string(&sprite_path).unwrap();
    std::fs::write(&sprite_path, format!("// hot-reload check\n{text}")).unwrap();
    for _ in 0..31 {
        g.step();
    }
    assert!(g.engine.renderer.shader_errors().is_empty(), "hot-reload errors: {:?}", g.engine.renderer.shader_errors());
}

#[test]
fn palette_mask_per_sprite_clean_rotation_override_matches_global() {
    let mut h = Headless::new(GfxConfig { virtual_size: (64, 64), guard: 8, ..Default::default() }, 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.set_palette(Some(Palette::from_hex(&[0x101020, 0xd0d0d0])));
    let alt = h.renderer.register_palette(Palette::from_hex(&[0x401010, 0xff5040])).unwrap();
    let bg = {
        let px = [200u8, 200, 200, 255].repeat(64 * 64);
        h.renderer.add_sprite(64, 64, &px, None, (0, 0)).unwrap()
    };
    let mut mask_px = vec![0u8; 16 * 16 * 4];
    for y in 0..16 {
        for x in 0..16 {
            if x + y >= 15 {
                let i = (y * 16 + x) * 4;
                mask_px[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
    }
    let mask = h.renderer.add_sprite(16, 16, &mask_px, None, (8, 8)).unwrap();
    let angle = 22f32.to_radians();

    h.renderer.settings.clean_rotation = true;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 32.0));
        f.sprite(bg, Vec2::ZERO).layer(0).unlit();
        f.palette_mask(mask, Vec2::new(32.0, 32.0), alt).rotate(angle).scale(2.0, 2.0);
    }
    h.render();
    let global_on = h.renderer.read_final().2;

    h.renderer.settings.clean_rotation = false;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 32.0));
        f.sprite(bg, Vec2::ZERO).layer(0).unlit();
        f.palette_mask(mask, Vec2::new(32.0, 32.0), alt).rotate(angle).scale(2.0, 2.0).clean_rotation(true);
    }
    h.render();
    let per_mask_on = h.renderer.read_final().2;

    assert_eq!(per_mask_on, global_on, "PaletteMaskBuilder::clean_rotation(true) must match global Settings::clean_rotation = true");
}
