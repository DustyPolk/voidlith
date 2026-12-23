//! GPU `Headless` and `HeadlessGame` integration tests for living **Terrain Liquid**
//! ambient/wind surface waves, reactive **Wave Field** impulses with solid-wall blocking,
//! wave-tilted G-buffer normals & light glints, geometry guards, per-material `LiquidSurface`
//! profiles, and `Settings::liquid_waves` persistence.

use voidlith::gfx::{BufferView, GfxConfig, Settings, SettingsSave};
use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;

const ROCK: [u8; 4] = [110, 105, 100, 255];
const WATER: [u8; 4] = [40, 120, 210, 1];
const LAVA: [u8; 4] = [240, 100, 30, 1];
const OIL: [u8; 4] = [36, 30, 22, 1];
const ACID: [u8; 4] = [140, 230, 60, 1];

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2], img.2[i + 3]]
}

fn luma(c: [u8; 4]) -> u32 {
    c[0] as u32 + c[1] as u32 + c[2] as u32
}

fn is_blue_water(c: [u8; 4]) -> bool {
    c[2] > 90 && c[2] > c[0].saturating_add(30)
}

fn is_empty_black(c: [u8; 4]) -> bool {
    c[0] < 8 && c[1] < 8 && c[2] < 8
}

fn is_rock(c: [u8; 4]) -> bool {
    c[0] > 70 && c[1] > 70 && c[2] > 70 && c[0].abs_diff(c[2]) < 25
}

fn is_dark_oil(c: [u8; 4]) -> bool {
    !is_empty_black(c) && !is_blue_water(c) && c[0] >= c[2]
}

fn headless_scene(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 64, max_particles: 256, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

fn render_at(h: &mut Headless, tick: u64, w: u32, ht: u32) {
    h.renderer.set_time(tick, 0.0, 60.0);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(w as f32 * 0.5, ht as f32 * 0.5));
    h.render();
}

#[test]
fn settings_liquid_waves_defaults_and_save_roundtrip() {
    let def = Settings::default();
    assert_eq!(def.liquid_waves, 1.0);

    // Default value (1.0) is omitted from serialized JSON so v5 saves re-save byte-for-byte.
    let def_save = def.to_save();
    let def_json = serde_json::to_string(&def_save).unwrap();
    assert!(!def_json.contains("liquid_waves"), "default liquid_waves must be omitted from JSON: {def_json}");

    // Older JSON lacking `liquid_waves` deserializes cleanly to 1.0.
    let restored_def: SettingsSave = serde_json::from_str(&def_json).unwrap();
    assert_eq!(restored_def.liquid_waves, 1.0);
    Settings::check_save(&restored_def).unwrap();

    // Non-default values (0.0 and 1.75) serialize and round-trip cleanly.
    for val in [0.0f32, 1.75f32] {
        let mut s = Settings::default();
        s.liquid_waves = val;
        let save = s.to_save();
        let json = serde_json::to_string(&save).unwrap();
        assert!(json.contains("liquid_waves"), "non-default {val} must be serialized");
        let decoded: SettingsSave = serde_json::from_str(&json).unwrap();
        Settings::check_save(&decoded).unwrap();
        let mut dst = Settings::default();
        dst.apply_save(&decoded);
        assert_eq!(dst.liquid_waves, val);
    }

    // Non-finite values are rejected by `check_save` without mutating state.
    for bad_val in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut bad = def_save.clone();
        bad.liquid_waves = bad_val;
        assert!(Settings::check_save(&bad).is_err(), "non-finite {bad_val} must be rejected");
    }

    // Negative values clamp to 0.0 on `apply_save`.
    let mut neg = def_save;
    neg.liquid_waves = -2.5;
    let mut dst = Settings::default();
    dst.apply_save(&neg);
    assert_eq!(dst.liquid_waves, 0.0);
}

#[test]
fn settled_water_pool_displaces_whole_pixels_and_respects_zero_opt_out() {
    let (w, ht) = (96u32, 64u32);
    let mut h = headless_scene(w, ht);
    let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
    t.generate_materials(|x, y| {
        if y >= 48 || ((x < 8 || x >= 88) && y >= 24) {
            Some((ROCK, Material::Rock))
        } else if (8..88).contains(&x) && (28..48).contains(&y) {
            Some((WATER, Material::Water))
        } else {
            None
        }
    });

    // Verify default living surface (liquid_waves = 1.0) at zero wind.
    assert_eq!(h.renderer.settings.liquid_waves, 1.0);
    let mut saw_crest = false;
    let mut saw_trough = false;
    let mut saw_flat = false;
    let mut waterlines_over_time = Vec::new();
    let mut meniscus_lumas = Vec::new();

    for tick in [0u64, 15, 30, 45, 60] {
        render_at(&mut h, tick, w, ht);
        let albedo = h.renderer.read_buffer(BufferView::Albedo);
        let mut row_profile = Vec::new();
        for x in 10..86 {
            // At zero wind and scale=1.0, displacement must stay within ±1 px of y=28.
            assert!(is_empty_black(px(&albedo, x, 26)), "tick {tick} x={x}: idle wave must not crest >= 2 px");
            assert!(is_blue_water(px(&albedo, x, 29)), "tick {tick} x={x}: idle wave must not trough >= 2 px");

            let top_y = if is_blue_water(px(&albedo, x, 27)) {
                saw_crest = true;
                27
            } else if is_blue_water(px(&albedo, x, 28)) {
                saw_flat = true;
                28
            } else {
                assert!(is_empty_black(px(&albedo, x, 28)), "tick {tick} x={x}: troughed pixel must expose air");
                saw_trough = true;
                29
            };
            row_profile.push(top_y);
            if tick == 15 {
                meniscus_lumas.push(luma(px(&albedo, x, top_y)));
            }
        }
        // Subtle depth darkening: deep interior (y=44) is darker than upper subsurface (y=31).
        if tick == 15 {
            let shallow_avg: u32 = (14..82).map(|x| luma(px(&albedo, x, 31))).sum::<u32>() / 68;
            let deep_avg: u32 = (14..82).map(|x| luma(px(&albedo, x, 44))).sum::<u32>() / 68;
            assert!(deep_avg < shallow_avg, "deep pool ({deep_avg}) should be darker than upper subsurface ({shallow_avg})");
        }
        waterlines_over_time.push(row_profile);
    }

    assert!(saw_crest, "settled pool must show upward +1 px wave crests");
    assert!(saw_trough, "settled pool must show downward -1 px wave troughs");
    assert!(saw_flat, "settled pool must have neutral 0 px waterline pixels too");
    assert!(
        waterlines_over_time.windows(2).any(|pair| pair[0] != pair[1]),
        "waterline profile must animate over global world time"
    );

    // Broken meniscus glints: top waterline brightness varies instead of a uniform flat white ruler.
    let min_m = *meniscus_lumas.iter().min().unwrap();
    let max_m = *meniscus_lumas.iter().max().unwrap();
    assert!(max_m > min_m + 35, "meniscus should break into glints (min={min_m}, max={max_m})");

    // Underlying terrain pixels remain completely untouched.
    let terr = h.world.terrain.as_ref().unwrap();
    for x in 8..88 {
        assert_eq!(terr.material_at(x, 27), None, "PixelGrid above surface must stay empty");
        assert_eq!(terr.material_at(x, 28), Some(Material::Water), "PixelGrid at surface must stay Water");
    }

    // Opt-out: liquid_waves = 0.0 restores completely flat, motionless legacy surface.
    h.renderer.settings.liquid_waves = 0.0;
    render_at(&mut h, 0, w, ht);
    let flat_a0 = h.renderer.read_buffer(BufferView::Albedo);
    let flat_n0 = h.renderer.read_buffer(BufferView::Normal);
    for x in 10..86 {
        assert!(is_empty_black(px(&flat_a0, x, 27)), "liquid_waves=0 must have no crest at x={x}");
        assert!(is_blue_water(px(&flat_a0, x, 28)), "liquid_waves=0 must have flat surface at x={x}");
    }
    render_at(&mut h, 45, w, ht);
    let flat_a1 = h.renderer.read_buffer(BufferView::Albedo);
    let flat_n1 = h.renderer.read_buffer(BufferView::Normal);
    assert_eq!(flat_a0.2, flat_a1.2, "liquid_waves=0 albedo must be bit-identical across time");
    assert_eq!(flat_n0.2, flat_n1.2, "liquid_waves=0 normal must be bit-identical across time");
}

#[test]
fn wind_increases_surface_chop() {
    let (w, ht) = (96u32, 64u32);
    let mut h = headless_scene(w, ht);
    let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
    t.generate_materials(|x, y| {
        if y >= 48 || ((x < 8 || x >= 88) && y >= 22) {
            Some((ROCK, Material::Rock))
        } else if (8..88).contains(&x) && (28..48).contains(&y) {
            Some((WATER, Material::Water))
        } else {
            None
        }
    });

    let measure = |h: &mut Headless, wind: Vec2| -> (u32, u32) {
        h.renderer.settings.wind = wind;
        let mut max_excursion = 0u32;
        let mut roughness = 0u32;
        for tick in [5u64, 17, 29, 41, 53] {
            render_at(h, tick, w, ht);
            let albedo = h.renderer.read_buffer(BufferView::Albedo);
            let mut prev_y: Option<i32> = None;
            for x in 10..86 {
                let mut surf_y = 28i32;
                for y in 24..33 {
                    if is_blue_water(px(&albedo, x, y)) {
                        surf_y = y as i32;
                        break;
                    }
                }
                let exc = (surf_y - 28).unsigned_abs();
                max_excursion = max_excursion.max(exc);
                if let Some(p) = prev_y {
                    roughness += (surf_y - p).unsigned_abs();
                }
                prev_y = Some(surf_y);
            }
        }
        (max_excursion, roughness)
    };

    let (calm_exc, calm_rough) = measure(&mut h, Vec2::ZERO);
    let (wind_exc, wind_rough) = measure(&mut h, Vec2::new(2.2, 0.0));
    assert_eq!(calm_exc, 1, "calm idle water stays within ±1 px");
    assert!(
        wind_exc >= 2 || wind_rough > calm_rough + 20,
        "strong wind must increase surface chop: calm=({calm_exc}, {calm_rough}) vs wind=({wind_exc}, {wind_rough})"
    );
    assert!(wind_rough > calm_rough, "wind must produce rougher waterline than calm ({wind_rough} <= {calm_rough})");
}

#[test]
fn wave_tilted_normals_and_gloss_create_dynamic_light_glints() {
    let (w, ht) = (96u32, 64u32);
    let mut h = headless_scene(w, ht);
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.05, 0.05, 0.08);
    h.renderer.settings.specular_strength = 1.6;
    h.renderer.settings.specular_shininess = 18.0;

    let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
    t.generate_materials(|x, y| {
        if y >= 48 || ((x < 8 || x >= 88) && y >= 24) {
            Some((ROCK, Material::Rock))
        } else if (8..88).contains(&x) && (28..48).contains(&y) {
            Some((WATER, Material::Water))
        } else {
            None
        }
    });

    let draw_lit = |h: &mut Headless, tick: u64| {
        h.renderer.set_time(tick, 0.0, 60.0);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(w as f32 * 0.5, ht as f32 * 0.5));
        f.light(Light::point(Vec2::new(48.0, 20.0), 64.0).color(Color::hex(0xffdd99)).intensity(1.8).height(10.0));
        h.render();
    };

    // Wave-tilted G-buffer normals and gloss when liquid_waves = 1.0.
    draw_lit(&mut h, 10);
    let normal_t1 = h.renderer.read_buffer(BufferView::Normal);
    let gloss_t1 = h.renderer.read_buffer(BufferView::Gloss);
    let albedo_t1 = h.renderer.read_buffer(BufferView::Albedo);
    let lit_t1 = h.renderer.read_buffer(BufferView::Light);

    let mut min_nx = 255u8;
    let mut max_nx = 0u8;
    let mut max_gloss = 0u8;
    for x in 14..82 {
        let top_y = (26..31).find(|&y| is_blue_water(px(&albedo_t1, x, y))).unwrap();
        let n = px(&normal_t1, x, top_y);
        let g = px(&gloss_t1, x, top_y);
        min_nx = min_nx.min(n[0]);
        max_nx = max_nx.max(n[0]);
        max_gloss = max_gloss.max(g[0]);
    }
    assert!(max_nx > min_nx + 24, "wave slopes must tilt normal.r across the surface (min={min_nx}, max={max_nx})");
    assert!(max_gloss > 100, "non-glowing liquid surface must write non-zero gloss in normal.a (got {max_gloss})");

    // Moving crests shift the lit glints across time.
    draw_lit(&mut h, 35);
    let lit_t2 = h.renderer.read_buffer(BufferView::Light);
    let mut changed_lit_px = 0usize;
    let mut peak_wave_lit = 0u32;
    for x in 24..72 {
        for y in 27..31 {
            let a = px(&lit_t1, x, y);
            let b = px(&lit_t2, x, y);
            if a[0].abs_diff(b[0]) as u32 + a[1].abs_diff(b[1]) as u32 + a[2].abs_diff(b[2]) as u32 > 8 {
                changed_lit_px += 1;
            }
            peak_wave_lit = peak_wave_lit.max(luma(a));
        }
    }
    assert!(changed_lit_px >= 12, "moving wave normals must animate dynamic light glints ({changed_lit_px} px changed)");

    // Compare against flat mirror-still liquid (liquid_waves = 0.0): gloss is off so wave glints boost peak light.
    h.renderer.settings.liquid_waves = 0.0;
    draw_lit(&mut h, 10);
    let lit_flat = h.renderer.read_buffer(BufferView::Light);
    let gloss_flat = h.renderer.read_buffer(BufferView::Gloss);
    let mut peak_flat_lit = 0u32;
    for x in 24..72 {
        assert_eq!(px(&gloss_flat, x, 28)[0], 0, "liquid_waves=0 must write zero gloss at x={x}");
        for y in 27..31 {
            peak_flat_lit = peak_flat_lit.max(luma(px(&lit_flat, x, y)));
        }
    }
    assert!(
        peak_wave_lit > peak_flat_lit + 15,
        "glossy wave-tilted crests should catch brighter specular glints than flat water ({peak_wave_lit} vs {peak_flat_lit})"
    );

    // Non-ground normal.b == 0.0 guard: wet-ground pass must not darken/gloss liquid as solid ground.
    let wet_readings = voidlith::sim::weather::Readings { cover: 0.0, wetness: 1.0, ..Default::default() };
    h.renderer.apply_weather(&mut h.world, Some(&wet_readings), 0);
    h.renderer.settings.wet_gloss = 1.0;
    draw_lit(&mut h, 10);
    let lit_wet_flat = h.renderer.read_buffer(BufferView::Light);
    assert_eq!(
        px(&lit_wet_flat, 48, 28),
        px(&lit_flat, 48, 28),
        "liquid normal.b == 0.0 prevents wet-ground pass from treating liquid as solid rock"
    );
}

#[test]
fn geometry_guards_ceiling_puddle_stacked_liquids_and_falling_jet() {
    // Guard 1: solid ceiling right above water (and 1 px overhang) is never overwritten.
    {
        let (w, ht) = (80u32, 48u32);
        let mut h = headless_scene(w, ht);
        h.renderer.settings.wind = Vec2::new(2.0, 0.0);
        let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            // Basin A (x=6..34): rock ceiling at y=19 directly touching water at y=20..36.
            // Basin B (x=44..72): rock ceiling at y=18, 1 px air gap at y=19, water at y=20..36.
            if y >= 37 || x < 6 || (34..44).contains(&x) || x >= 72 {
                Some((ROCK, Material::Rock))
            } else if (6..34).contains(&x) && y == 19 {
                Some((ROCK, Material::Rock))
            } else if (44..72).contains(&x) && y == 18 {
                Some((ROCK, Material::Rock))
            } else if y >= 20 {
                Some((WATER, Material::Water))
            } else {
                None
            }
        });
        for tick in (0..60).step_by(6) {
            render_at(&mut h, tick, w, ht);
            let albedo = h.renderer.read_buffer(BufferView::Albedo);
            let mat = h.renderer.read_buffer(BufferView::Material);
            for x in 8..32 {
                assert!(is_rock(px(&albedo, x, 19)), "tick {tick} x={x}: direct ceiling overwritten");
                assert_eq!(px(&mat, x, 19)[1], 255, "tick {tick} x={x}: ceiling occluder lost");
                assert!(is_blue_water(px(&albedo, x, 20)), "tick {tick} x={x}: ceiling-covered water must not trough");
            }
            for x in 46..70 {
                assert!(is_rock(px(&albedo, x, 18)), "tick {tick} x={x}: overhang ceiling overwritten");
                assert_eq!(px(&mat, x, 18)[1], 255, "tick {tick} x={x}: overhang occluder lost");
            }
        }
    }

    // Guard 2: 1 px puddle has zero displacement and never blinks empty; 2 px puddle never exposes floor.
    {
        let (w, ht) = (80u32, 48u32);
        let mut h = headless_scene(w, ht);
        h.renderer.settings.wind = Vec2::new(2.0, 0.0);
        let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            // Left basin (x=6..34): 1 px deep water at y=35 on rock floor y=36.
            // Right basin (x=44..72): 2 px deep water at y=34..35 on rock floor y=36.
            if y >= 36 || x < 6 || (34..44).contains(&x) || x >= 72 {
                Some((ROCK, Material::Rock))
            } else if (6..34).contains(&x) && y == 35 {
                Some((WATER, Material::Water))
            } else if (44..72).contains(&x) && (34..36).contains(&y) {
                Some((WATER, Material::Water))
            } else {
                None
            }
        });
        for tick in (0..60).step_by(5) {
            render_at(&mut h, tick, w, ht);
            let albedo = h.renderer.read_buffer(BufferView::Albedo);
            for x in 8..32 {
                assert!(is_empty_black(px(&albedo, x, 34)), "tick {tick} x={x}: 1 px puddle must have zero upward crest");
                assert!(is_blue_water(px(&albedo, x, 35)), "tick {tick} x={x}: 1 px puddle must never blink empty");
            }
            for x in 46..70 {
                assert!(is_blue_water(px(&albedo, x, 34)), "tick {tick} x={x}: 2 px puddle top row must not trough");
                assert!(is_blue_water(px(&albedo, x, 35)), "tick {tick} x={x}: 2 px puddle floor row must never blink empty");
            }
        }
    }

    // Guard 3: Stacked Oil on Water displaces only at open-air Oil surface; internal boundary stays clean.
    {
        let (w, ht) = (80u32, 48u32);
        let mut h = headless_scene(w, ht);
        let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            if y >= 40 || ((x < 6 || x >= 74) && y >= 18) {
                Some((ROCK, Material::Rock))
            } else if (6..74).contains(&x) && (22..26).contains(&y) {
                Some((OIL, Material::Oil))
            } else if (6..74).contains(&x) && (26..40).contains(&y) {
                Some((WATER, Material::Water))
            } else {
                None
            }
        });
        let mut oil_crested = false;
        let mut oil_troughed = false;
        for tick in (0..60).step_by(6) {
            render_at(&mut h, tick, w, ht);
            let albedo = h.renderer.read_buffer(BufferView::Albedo);
            for x in 8..72 {
                if is_dark_oil(px(&albedo, x, 21)) {
                    oil_crested = true;
                }
                if is_empty_black(px(&albedo, x, 22)) {
                    oil_troughed = true;
                }
                // Internal Oil/Water interface at y=25 (Oil) and y=26 (Water) must stay pixel-exact.
                assert!(is_dark_oil(px(&albedo, x, 25)), "tick {tick} x={x}: bottom Oil row torn/corrupted");
                assert!(is_blue_water(px(&albedo, x, 26)), "tick {tick} x={x}: top Water row under Oil displaced");
            }
        }
        assert!(oil_crested && oil_troughed, "open-air Oil surface must displace (crest={oil_crested}, trough={oil_troughed})");
    }

    // Guard 4: Narrow falling water jet suppresses vertical cresting into mid-air and shows froth brightening.
    {
        let (w, ht) = (80u32, 48u32);
        let mut h = headless_scene(w, ht);
        h.renderer.settings.wind = Vec2::new(2.0, 0.0);
        let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            // 2 px falling water jet at x=20..22, y=10..30 surrounded by empty air.
            // Reference settled water basin at x=42..72, y=24..40.
            if (20..22).contains(&x) && (10..30).contains(&y) {
                Some((WATER, Material::Water))
            } else if (40..74).contains(&x) && (y >= 40 || ((x == 40 || x == 73) && y >= 22)) {
                Some((ROCK, Material::Rock))
            } else if (41..73).contains(&x) && (24..40).contains(&y) {
                Some((WATER, Material::Water))
            } else {
                None
            }
        });
        let mut jet_luma_sum = 0u32;
        let mut jet_samples = 0u32;
        let mut pool_luma_sum = 0u32;
        let mut pool_samples = 0u32;
        for tick in (0..40).step_by(8) {
            render_at(&mut h, tick, w, ht);
            let albedo = h.renderer.read_buffer(BufferView::Albedo);
            // Mid-air above and beside the jet must stay empty (no floating wave crests!).
            assert!(is_empty_black(px(&albedo, 20, 9)), "tick {tick}: jet crested into air above");
            assert!(is_empty_black(px(&albedo, 21, 9)), "tick {tick}: jet crested into air above");
            for y in 10..30 {
                assert!(is_empty_black(px(&albedo, 19, y)), "tick {tick} y={y}: jet leaked left");
                assert!(is_empty_black(px(&albedo, 22, y)), "tick {tick} y={y}: jet leaked right");
                jet_luma_sum += luma(px(&albedo, 20, y));
                jet_samples += 1;
            }
            for x in 46..68 {
                pool_luma_sum += luma(px(&albedo, x, 32));
                pool_samples += 1;
            }
        }
        let jet_avg = jet_luma_sum / jet_samples;
        let pool_avg = pool_luma_sum / pool_samples;
        assert!(jet_avg > pool_avg + 30, "narrow falling jet should show froth brightening ({jet_avg} vs settled {pool_avg})");
    }
}

#[derive(Clone)]
struct PoolGame;

impl Game for PoolGame {
    fn update(&mut self, _ctx: &mut Ctx) {}
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(48.0, 32.0));
    }
}

#[test]
fn waves_pause_on_pause_world_and_hitstop_and_reverse_on_rewind() {
    let mut cfg = Config::new("liquid-time");
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 32, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, |ctx| {
        let t = ctx.world.create_terrain(96, 64, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            if y >= 48 || ((x < 8 || x >= 88) && y >= 24) {
                Some((ROCK, Material::Rock))
            } else if (8..88).contains(&x) && (28..48).contains(&y) {
                Some((WATER, Material::Water))
            } else {
                None
            }
        });
        PoolGame
    })
    .unwrap();
    h.engine.keep_rewind(64);

    for _ in 0..20 {
        h.step();
    }
    let at_20 = h.engine.renderer.read_final().2;

    for _ in 0..20 {
        h.step();
    }
    let at_40 = h.engine.renderer.read_final().2;
    assert_ne!(at_20, at_40, "waves must advance between tick 20 and tick 40");

    // Pause world: waves must freeze bit-identically.
    h.engine.time.pause_world(true);
    for _ in 0..15 {
        h.step();
    }
    let while_paused = h.engine.renderer.read_final().2;
    assert_eq!(while_paused, at_40, "waves must freeze cleanly during pause_world");
    h.engine.time.pause_world(false);

    // Hitstop: waves must freeze cleanly.
    h.step();
    let before_hitstop = h.engine.renderer.read_final().2;
    h.engine.time.hitstop(10);
    for _ in 0..5 {
        h.step();
    }
    let during_hitstop = h.engine.renderer.read_final().2;
    assert_eq!(during_hitstop, before_hitstop, "waves must freeze cleanly during hitstop");

    // Clear remaining hitstop, then rewind back to tick 20 and verify exact reproduction.
    for _ in 0..6 {
        h.step();
    }
    let current = h.engine.time.tick;
    let delta = current.saturating_sub(20);
    h.engine.time.rewind(delta);
    // `rewind` is applied at the end of the next tick, landing on `current - delta + 1` or `20`.
    h.step();
    // Step back cleanly until world_ticks == 20 to verify exact rewind reproduction.
    while h.engine.time.world_ticks() > 20 {
        let back = h.engine.time.world_ticks() - 20;
        h.engine.time.rewind(back + 1);
        h.step();
    }
    assert_eq!(h.engine.time.world_ticks(), 20);
    let rewound = h.engine.renderer.read_final().2;
    assert_eq!(rewound, at_20, "rewinding back to world_tick 20 must reproduce the exact wave state");
}

fn surface_y_at(albedo: &(u32, u32, Vec<u8>), x: u32, y_min: u32, y_max: u32) -> u32 {
    (y_min..=y_max).find(|&y| is_blue_water(px(albedo, x, y))).unwrap_or(y_max)
}

#[test]
fn wave_impulse_creates_travelling_crests_normal_glints_and_splash_froth_then_decays() {
    let (w, ht) = (128u32, 64u32);
    let mut h = headless_scene(w, ht);
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.05, 0.05, 0.08);
    h.renderer.settings.specular_strength = 1.6;
    h.renderer.settings.specular_shininess = 18.0;

    let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
    t.generate_materials(|x, y| {
        if y >= 48 || ((x < 8 || x >= 120) && y >= 20) {
            Some((ROCK, Material::Rock))
        } else if (8..120).contains(&x) && (28..48).contains(&y) {
            Some((WATER, Material::Water))
        } else {
            None
        }
    });

    let draw_lit = |h: &mut Headless, tick: u64| {
        h.renderer.set_time(tick, 0.0, 60.0);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(w as f32 * 0.5, ht as f32 * 0.5));
        f.light(Light::point(Vec2::new(64.0, 18.0), 80.0).color(Color::hex(0xffdd99)).intensity(1.8).height(10.0));
        h.render();
    };

    // Capture calm baselines at ticks 0, 14, and 50 (no impulses).
    draw_lit(&mut h, 0);
    let calm_a0 = h.renderer.read_buffer(BufferView::Albedo);
    let calm_n0 = h.renderer.read_buffer(BufferView::Normal);
    draw_lit(&mut h, 14);
    let calm_a14 = h.renderer.read_buffer(BufferView::Albedo);
    draw_lit(&mut h, 50);
    let calm_a50 = h.renderer.read_buffer(BufferView::Albedo);

    let calm_center_luma: u32 = (60..=68).map(|x| luma(px(&calm_a0, x, surface_y_at(&calm_a0, x, 22, 34)))).sum::<u32>() / 9;

    // Emit a strong Wave Impulse at the pool center (64, 28) with amplitude 3.5 and reach 52 px.
    h.world.wave(Vec2::new(64.0, 28.0), 3.5, 52.0);
    draw_lit(&mut h, 0);
    let imp_a0 = h.renderer.read_buffer(BufferView::Albedo);
    let imp_n0 = h.renderer.read_buffer(BufferView::Normal);
    let imp_l0 = h.renderer.read_buffer(BufferView::Light);

    // At age 0: strong upward crest (2..=4 px) near center, calm at outer ring (x=86..98).
    let mut center_max_crest_0 = 0i32;
    let mut center_max_abs_disp_0 = 0i32;
    let mut flank_normal_diff = 0u32;
    let mut crest_luma_sum = 0u32;
    let mut crest_luma_n = 0u32;
    for x in 56..=72 {
        let sy = surface_y_at(&imp_a0, x, 22, 34) as i32;
        center_max_crest_0 = center_max_crest_0.max(28 - sy);
        center_max_abs_disp_0 = center_max_abs_disp_0.max((sy - 28).abs());
        assert!((sy - 28).abs() <= 4, "displacement at x={x} exceeded ±4 px clamp (y={sy})");
        if (60..=68).contains(&x) {
            crest_luma_sum += luma(px(&imp_a0, x, sy as u32));
            crest_luma_n += 1;
        }
        let n_imp = px(&imp_n0, x, sy as u32);
        let sy_calm = surface_y_at(&calm_a0, x, 22, 34);
        let n_calm = px(&calm_n0, x, sy_calm);
        flank_normal_diff = flank_normal_diff.max(n_imp[0].abs_diff(n_calm[0]) as u32);
    }
    assert!(center_max_crest_0 >= 2, "strong impulse must crest >= 2 px upward at center (got {center_max_crest_0})");
    assert!(center_max_abs_disp_0 <= 4, "displacement must stay within ±4 px");
    let crest_avg_luma = crest_luma_sum / crest_luma_n;
    assert!(
        crest_avg_luma > calm_center_luma + 20,
        "energetic splash crest should show froth brightening ({crest_avg_luma} vs calm {calm_center_luma})"
    );
    assert!(flank_normal_diff >= 25, "impulse crest flanks must tilt G-buffer normal.r (max diff={flank_normal_diff})");
    // Dynamic light buffer responds across the splash crest.
    let peak_lit_0 = (56..=72)
        .map(|x| {
            let sy = surface_y_at(&imp_a0, x, 22, 34);
            luma(px(&imp_l0, x, sy))
        })
        .max()
        .unwrap();
    assert!(peak_lit_0 > 80, "splash crest should catch bright dynamic lighting (got {peak_lit_0})");

    // Outer ring (x=88..100, 24..36 px from center) is still undisturbed at age 0.
    for x in 88..=100 {
        let sy_imp = surface_y_at(&imp_a0, x, 22, 34);
        let sy_calm = surface_y_at(&calm_a0, x, 22, 34);
        assert_eq!(sy_imp, sy_calm, "outer ring x={x} should remain undisturbed at age 0");
    }

    // Advance 14 ticks: wave front (speed 1.25 px/tick -> ~17.5 px) propagates outward into x=78..94.
    let no_bubbles = voidlith::sim::bubbles::Bubbles::default();
    for _ in 0..14 {
        h.world.waves.tick(&no_bubbles);
    }
    draw_lit(&mut h, 14);
    let imp_a14 = h.renderer.read_buffer(BufferView::Albedo);
    let mut outer_shifted_cols = 0usize;
    let mut outer_max_delta = 0i32;
    for x in 76..=94 {
        let sy_imp = surface_y_at(&imp_a14, x, 22, 34) as i32;
        let sy_calm = surface_y_at(&calm_a14, x, 22, 34) as i32;
        let delta = (sy_imp - sy_calm).abs();
        if delta > 0 {
            outer_shifted_cols += 1;
        }
        outer_max_delta = outer_max_delta.max(delta);
    }
    assert!(
        outer_shifted_cols >= 3 && outer_max_delta >= 1,
        "travelling wave front must reach outer ring by tick 14 (shifted={outer_shifted_cols}, max_delta={outer_max_delta})"
    );

    // Advance past decay_ticks (total 50 ticks > 45): waves expire and rendering returns bit-identically to calm.
    for _ in 14..50 {
        h.world.waves.tick(&no_bubbles);
    }
    assert!(h.world.waves.is_empty(), "impulse must expire after decay_ticks");
    draw_lit(&mut h, 50);
    let imp_a50 = h.renderer.read_buffer(BufferView::Albedo);
    assert_eq!(imp_a50.2, calm_a50.2, "after impulse decays, rendered albedo must return bit-identically to calm ambient");
}

#[test]
fn solid_basin_wall_blocks_wave_impulses_from_neighbouring_basin() {
    let (w, ht) = (96u32, 64u32);
    let mut h = headless_scene(w, ht);
    let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
    t.generate_materials(|x, y| {
        // Two adjacent water basins at y=28..48 separated by a 4 px stone wall at x=46..50,
        // flush with the outer walls (y >= 24).
        if y >= 48 || ((x < 8 || x >= 88) && y >= 20) || ((46..50).contains(&x) && y >= 24) {
            Some((ROCK, Material::Rock))
        } else if (8..46).contains(&x) && (28..48).contains(&y) {
            Some((WATER, Material::Water))
        } else if (50..88).contains(&x) && (28..48).contains(&y) {
            Some((WATER, Material::Water))
        } else {
            None
        }
    });

    let sample_ticks = [0u64, 8, 16, 24];
    let mut calm_albedos = Vec::new();
    let mut calm_normals = Vec::new();
    for &tick in &sample_ticks {
        render_at(&mut h, tick, w, ht);
        calm_albedos.push(h.renderer.read_buffer(BufferView::Albedo));
        calm_normals.push(h.renderer.read_buffer(BufferView::Normal));
    }

    // Emit a strong impulse in Basin A near the dividing wall with radius 56 (reaches well past Basin B).
    h.world.wave(Vec2::new(34.0, 28.0), 4.0, 56.0);
    let no_bubbles = voidlith::sim::bubbles::Bubbles::default();
    let mut basin_a_crested = false;
    let mut prev_tick = 0u64;
    for (idx, &tick) in sample_ticks.iter().enumerate() {
        for _ in prev_tick..tick {
            h.world.waves.tick(&no_bubbles);
        }
        prev_tick = tick;
        render_at(&mut h, tick, w, ht);
        let albedo = h.renderer.read_buffer(BufferView::Albedo);
        let normal = h.renderer.read_buffer(BufferView::Normal);

        // Basin A reacts strongly.
        for x in 12..44 {
            let sy = surface_y_at(&albedo, x, 22, 34) as i32;
            if 28 - sy >= 2 {
                basin_a_crested = true;
            }
        }
        // Basin B must remain pixel-for-pixel identical to its calm baseline (wall blocks the impulse).
        for y in 22..36 {
            for x in 50..88 {
                assert_eq!(
                    px(&albedo, x, y),
                    px(&calm_albedos[idx], x, y),
                    "tick {tick} ({x},{y}): Basin B albedo changed despite solid dividing wall"
                );
                assert_eq!(
                    px(&normal, x, y),
                    px(&calm_normals[idx], x, y),
                    "tick {tick} ({x},{y}): Basin B normal changed despite solid dividing wall"
                );
            }
        }
    }
    assert!(basin_a_crested, "Basin A must visibly crest >= 2 px from the impulse");

    // Stacked cave pools separated by a horizontal stone floor also block vertical impulse bleed.
    let mut h_stack = headless_scene(64, 64);
    let ts = h_stack.world.create_terrain(64, 64, Vec2::ZERO, 10);
    ts.generate_materials(|x, y| {
        if x < 6 || x >= 58 || y >= 50 || (26..30).contains(&y) {
            Some((ROCK, Material::Rock))
        } else if (16..26).contains(&y) || (36..50).contains(&y) {
            Some((WATER, Material::Water))
        } else {
            None
        }
    });
    render_at(&mut h_stack, 0, 64, 64);
    let lower_calm = h_stack.renderer.read_buffer(BufferView::Albedo);
    h_stack.world.wave(Vec2::new(32.0, 16.0), 4.0, 48.0);
    render_at(&mut h_stack, 0, 64, 64);
    let lower_imp = h_stack.renderer.read_buffer(BufferView::Albedo);
    let upper_crest = (26..=38).map(|x| 28i32.min(16 - surface_y_at(&lower_imp, x, 10, 22) as i32)).max().unwrap();
    assert!(upper_crest >= 2, "upper cave pool must crest from impulse (got {upper_crest})");
    for y in 31..42 {
        for x in 8..56 {
            assert_eq!(
                px(&lower_imp, x, y),
                px(&lower_calm, x, y),
                "stacked cave floor must block upper-pool impulse from bleeding to lower pool at ({x},{y})"
            );
        }
    }
}

#[test]
fn wave_impulse_in_zero_time_bubble_renders_frozen_while_outside_propagates_and_decays() {
    use voidlith::sim::bubbles::BubbleShape;

    #[derive(Clone)]
    struct WidePoolGame;
    impl Game for WidePoolGame {
        fn update(&mut self, _ctx: &mut Ctx) {}
        fn draw(&self, frame: &mut Frame) {
            frame.camera(Vec2::new(64.0, 32.0));
        }
    }

    let mut cfg = Config::new("wave-bubble");
    cfg.gfx = GfxConfig { virtual_size: (128, 64), guard: 8, max_sprites: 32, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, |ctx| {
        let t = ctx.world.create_terrain(128, 64, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            if y >= 48 || ((x < 6 || x >= 122 || (62..66).contains(&x)) && y >= 20) {
                Some((ROCK, Material::Rock))
            } else if (6..62).contains(&x) && (28..48).contains(&y) {
                Some((WATER, Material::Water))
            } else if (66..122).contains(&x) && (28..48).contains(&y) {
                Some((WATER, Material::Water))
            } else {
                None
            }
        });
        // Freeze Left Basin around (34, 28) in a 0.0 Time Bubble.
        ctx.time.bubble(1, BubbleShape::circle(Vec2::new(34.0, 28.0), 16.0), 0.0);
        // Emit identical strong impulses in Left (frozen) and Right (normal) basins.
        ctx.world.wave(Vec2::new(34.0, 28.0), 4.0, 24.0);
        ctx.world.wave(Vec2::new(94.0, 28.0), 4.0, 24.0);
        WidePoolGame
    })
    .unwrap();

    let max_crest_in = |albedo: &(u32, u32, Vec<u8>), xs: std::ops::RangeInclusive<u32>| -> i32 {
        xs.map(|x| 28 - surface_y_at(albedo, x, 22, 34) as i32).max().unwrap_or(0)
    };

    // Step 1: both impulses are active (left age=0.0, right age=1.0) and crest >= 2 px at center.
    h.step();
    let a1 = h.engine.renderer.read_buffer(BufferView::Albedo);
    assert!(max_crest_in(&a1, 30..=38) >= 2, "frozen basin must crest >= 2 px at start");
    assert!(max_crest_in(&a1, 90..=98) >= 2, "outside basin must crest >= 2 px at start");

    // Step 55 more ticks (past decay_ticks = 45):
    // outside impulse propagates and expires completely; frozen impulse stays alive at age 0.0 mid-crest!
    for _ in 0..55 {
        h.step();
    }
    assert_eq!(h.engine.world.waves.len(), 1, "only the frozen impulse should remain active");
    let remaining = h.engine.world.waves.as_slice()[0];
    assert_eq!(remaining.pos, Vec2::new(34.0, 28.0));
    assert_eq!(remaining.age.to_bits(), 0.0f32.to_bits(), "frozen impulse age must remain bit-identically 0.0");

    let a_end = h.engine.renderer.read_buffer(BufferView::Albedo);
    let frozen_crest = max_crest_in(&a_end, 30..=38);
    let outside_max_exc = (70..=118)
        .map(|x| (surface_y_at(&a_end, x, 22, 34) as i32 - 28).abs())
        .max()
        .unwrap();
    assert!(frozen_crest >= 2, "impulse inside 0.0 Time Bubble must stay frozen mid-crest (got {frozen_crest})");
    assert!(outside_max_exc <= 1, "impulse outside Time Bubble must decay back to ±1 px ambient (got {outside_max_exc})");
}

#[test]
fn liquid_waves_zero_suppresses_wave_impulse_rendering() {
    let (w, ht) = (96u32, 64u32);
    let mut h = headless_scene(w, ht);
    h.renderer.settings.liquid_waves = 0.0;
    let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
    t.generate_materials(|x, y| {
        if y >= 48 || ((x < 8 || x >= 88) && y >= 20) {
            Some((ROCK, Material::Rock))
        } else if (8..88).contains(&x) && (28..48).contains(&y) {
            Some((WATER, Material::Water))
        } else {
            None
        }
    });

    render_at(&mut h, 0, w, ht);
    let flat_albedo = h.renderer.read_buffer(BufferView::Albedo);
    let flat_normal = h.renderer.read_buffer(BufferView::Normal);

    // Emit strong impulses right on the surface while liquid_waves == 0.0.
    h.world.wave(Vec2::new(48.0, 28.0), 4.0, 48.0);
    h.world.wave(Vec2::new(28.0, 28.0), 3.5, 40.0);
    render_at(&mut h, 0, w, ht);
    let imp_albedo = h.renderer.read_buffer(BufferView::Albedo);
    let imp_normal = h.renderer.read_buffer(BufferView::Normal);

    assert_eq!(imp_albedo.2, flat_albedo.2, "liquid_waves=0 must suppress impulse albedo displacement completely");
    assert_eq!(imp_normal.2, flat_normal.2, "liquid_waves=0 must suppress impulse normal tilting completely");
    for x in 10..86 {
        assert!(is_empty_black(px(&imp_albedo, x, 27)), "liquid_waves=0 must show no upward crest at x={x}");
        assert!(is_blue_water(px(&imp_albedo, x, 28)), "liquid_waves=0 must show flat waterline at x={x}");
    }
}

#[test]
fn strong_wave_impulses_still_obey_ceiling_puddle_stacked_and_falling_jet_guards() {
    // Ceiling & 1 px overhang under a strong 4 px impulse.
    {
        let (w, ht) = (80u32, 48u32);
        let mut h = headless_scene(w, ht);
        let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            if y >= 37 || x < 6 || (34..44).contains(&x) || x >= 72 {
                Some((ROCK, Material::Rock))
            } else if (6..34).contains(&x) && y == 19 {
                Some((ROCK, Material::Rock))
            } else if (44..72).contains(&x) && y == 18 {
                Some((ROCK, Material::Rock))
            } else if y >= 20 {
                Some((WATER, Material::Water))
            } else {
                None
            }
        });
        h.world.wave(Vec2::new(20.0, 20.0), 4.0, 32.0);
        h.world.wave(Vec2::new(58.0, 20.0), 4.0, 32.0);
        let no_bubbles = voidlith::sim::bubbles::Bubbles::default();
        for tick in 0..12 {
            render_at(&mut h, tick, w, ht);
            let albedo = h.renderer.read_buffer(BufferView::Albedo);
            let mat = h.renderer.read_buffer(BufferView::Material);
            for x in 8..32 {
                assert!(is_rock(px(&albedo, x, 19)), "tick {tick} x={x}: strong impulse overwrote direct ceiling");
                assert_eq!(px(&mat, x, 19)[1], 255, "tick {tick} x={x}: ceiling occluder lost");
                assert!(is_blue_water(px(&albedo, x, 20)), "tick {tick} x={x}: ceiling-covered water troughed");
            }
            for x in 46..70 {
                assert!(is_rock(px(&albedo, x, 18)), "tick {tick} x={x}: strong impulse overwrote 1 px overhang");
                assert_eq!(px(&mat, x, 18)[1], 255, "tick {tick} x={x}: overhang occluder lost");
                // Air above overhang must NEVER leak water upward through solid rock!
                assert!(is_empty_black(px(&albedo, x, 17)), "tick {tick} x={x}: crest leaked above solid overhang");
            }
            h.world.waves.tick(&no_bubbles);
        }
    }

    // 1 px and 2 px shallow puddles under a strong 4 px impulse.
    {
        let (w, ht) = (80u32, 48u32);
        let mut h = headless_scene(w, ht);
        let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            if y >= 36 || x < 6 || (34..44).contains(&x) || x >= 72 {
                Some((ROCK, Material::Rock))
            } else if (6..34).contains(&x) && y == 35 {
                Some((WATER, Material::Water))
            } else if (44..72).contains(&x) && (34..36).contains(&y) {
                Some((WATER, Material::Water))
            } else {
                None
            }
        });
        h.world.wave(Vec2::new(20.0, 35.0), 4.0, 32.0);
        h.world.wave(Vec2::new(58.0, 34.0), 4.0, 32.0);
        let no_bubbles = voidlith::sim::bubbles::Bubbles::default();
        for tick in 0..12 {
            render_at(&mut h, tick, w, ht);
            let albedo = h.renderer.read_buffer(BufferView::Albedo);
            for x in 8..32 {
                assert!(is_empty_black(px(&albedo, x, 34)), "tick {tick} x={x}: 1 px puddle crested under strong impulse");
                assert!(is_blue_water(px(&albedo, x, 35)), "tick {tick} x={x}: 1 px puddle blinked empty under strong impulse");
            }
            for x in 46..70 {
                assert!(is_empty_black(px(&albedo, x, 32)), "tick {tick} x={x}: 2 px puddle crested > 1 px under strong impulse");
                assert!(is_blue_water(px(&albedo, x, 34)), "tick {tick} x={x}: 2 px puddle troughed under strong impulse");
                assert!(is_blue_water(px(&albedo, x, 35)), "tick {tick} x={x}: 2 px puddle exposed floor under strong impulse");
            }
            h.world.waves.tick(&no_bubbles);
        }
    }

    // Stacked Oil on Water + narrow falling jet under strong 4 px impulses.
    {
        let (w, ht) = (80u32, 48u32);
        let mut h = headless_scene(w, ht);
        let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            if (14..16).contains(&x) && (10..30).contains(&y) {
                Some((WATER, Material::Water))
            } else if (28..74).contains(&x) && (y >= 40 || ((x == 28 || x == 73) && y >= 18)) {
                Some((ROCK, Material::Rock))
            } else if (29..73).contains(&x) && (22..26).contains(&y) {
                Some((OIL, Material::Oil))
            } else if (29..73).contains(&x) && (26..40).contains(&y) {
                Some((WATER, Material::Water))
            } else {
                None
            }
        });
        h.world.wave(Vec2::new(15.0, 10.0), 4.0, 24.0);
        h.world.wave(Vec2::new(50.0, 22.0), 4.0, 32.0);
        let no_bubbles = voidlith::sim::bubbles::Bubbles::default();
        for tick in 0..10 {
            render_at(&mut h, tick, w, ht);
            let albedo = h.renderer.read_buffer(BufferView::Albedo);
            // Falling jet must not sprout floating wave crests above or beside it.
            assert!(is_empty_black(px(&albedo, 14, 9)), "tick {tick}: falling jet crested above under strong impulse");
            assert!(is_empty_black(px(&albedo, 15, 9)), "tick {tick}: falling jet crested above under strong impulse");
            // Internal Oil/Water boundary at y=25/26 stays clean.
            for x in 31..71 {
                assert!(is_dark_oil(px(&albedo, x, 25)), "tick {tick} x={x}: Oil bottom row torn under strong impulse");
                assert!(is_blue_water(px(&albedo, x, 26)), "tick {tick} x={x}: Water under Oil displaced under strong impulse");
            }
            h.world.waves.tick(&no_bubbles);
        }
    }
}

fn non_empty_surface_y(albedo: &(u32, u32, Vec<u8>), x: u32, y_min: u32, y_max: u32) -> u32 {
    (y_min..=y_max).find(|&y| !is_empty_black(px(albedo, x, y))).unwrap_or(y_max)
}

#[test]
fn per_material_liquid_surfaces_render_distinct_water_lava_oil_and_acid_characters() {
    use voidlith::world::materials::{LiquidSurface, MaterialDef, Phase};

    let (w, ht) = (96u32, 64u32);
    let make_pool = |mat: Material, col: [u8; 4]| -> Headless {
        let mut h = headless_scene(w, ht);
        h.renderer.settings.lighting = true;
        h.renderer.settings.ambient = Color::linear(0.05, 0.05, 0.08);
        h.renderer.settings.specular_strength = 1.8;
        h.renderer.settings.specular_shininess = 18.0;
        let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            if y >= 48 || ((x < 8 || x >= 88) && y >= 20) {
                Some((ROCK, Material::Rock))
            } else if (8..88).contains(&x) && (28..48).contains(&y) {
                Some((col, mat))
            } else {
                None
            }
        });
        h
    };
    let draw_lit = |h: &mut Headless, tick: u64| {
        h.renderer.set_time(tick, 0.0, 60.0);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(w as f32 * 0.5, ht as f32 * 0.5));
        f.light(Light::point(Vec2::new(48.0, 18.0), 72.0).color(Color::hex(0xffe0aa)).intensity(2.0).height(10.0));
        h.render();
    };

    // 1. Water baseline: cool glints, moderate gloss.
    let mut h_water = make_pool(Material::Water, WATER);
    draw_lit(&mut h_water, 12);
    let water_albedo = h_water.renderer.read_buffer(BufferView::Albedo);
    let water_gloss = h_water.renderer.read_buffer(BufferView::Gloss);
    let water_max_gloss = (14..82).map(|x| px(&water_gloss, x, non_empty_surface_y(&water_albedo, x, 24, 32))[0]).max().unwrap();
    let water_surf_luma: u32 = (14..82).map(|x| luma(px(&water_albedo, x, non_empty_surface_y(&water_albedo, x, 24, 32)))).sum::<u32>() / 68;

    // 2. Lava: glowing crest/crust modulation, zero gloss, ZERO white foam even on strong splashes, low wind chop.
    let mut h_lava = make_pool(Material::Lava, LAVA);
    draw_lit(&mut h_lava, 12);
    let lava_albedo = h_lava.renderer.read_buffer(BufferView::Albedo);
    let lava_gloss = h_lava.renderer.read_buffer(BufferView::Gloss);
    let lava_mat = h_lava.renderer.read_buffer(BufferView::Material);
    let mut lava_min_luma = u32::MAX;
    let mut lava_max_luma = 0u32;
    let mut lava_min_glow = u8::MAX;
    let mut lava_max_glow = 0u8;
    for x in 14..82 {
        let sy = non_empty_surface_y(&lava_albedo, x, 24, 32);
        let c = px(&lava_albedo, x, sy);
        let g = px(&lava_gloss, x, sy)[0];
        let m_glow = px(&lava_mat, x, sy)[0];
        assert_eq!(g, 0, "Lava must write zero specular gloss at x={x}");
        assert!(c[2] < 95 && c[0] > c[2].saturating_add(90), "Lava calm surface must not have white foam at x={x}: {c:?}");
        lava_min_luma = lava_min_luma.min(luma(c));
        lava_max_luma = lava_max_luma.max(luma(c));
        lava_min_glow = lava_min_glow.min(m_glow);
        lava_max_glow = lava_max_glow.max(m_glow);
    }
    assert!(
        lava_max_luma > lava_min_luma + 18,
        "Lava surface must show glowing crest/crust brightness variation (min={lava_min_luma}, max={lava_max_luma})"
    );
    assert!(
        lava_max_glow > lava_min_glow + 8,
        "Lava surface must modulate emissive glow across crests/crusts (min={lava_min_glow}, max={lava_max_glow})"
    );

    // Even under a strong splash impulse, Lava must NEVER produce white foam.
    h_lava.world.wave(Vec2::new(48.0, 28.0), 3.8, 44.0);
    draw_lit(&mut h_lava, 12);
    let lava_splash = h_lava.renderer.read_buffer(BufferView::Albedo);
    for x in 30..66 {
        let sy = non_empty_surface_y(&lava_splash, x, 23, 33);
        let c = px(&lava_splash, x, sy);
        assert!(c[2] < 95 && c[0] > c[2].saturating_add(90), "Lava splash crest must stay fiery with zero white foam at x={x}: {c:?}");
    }

    // Wind chop comparison: Water reacts far more strongly to wind than viscous Lava.
    let measure_wind_roughness = |h: &mut Headless| -> u32 {
        h.world.waves.clear();
        h.renderer.settings.wind = Vec2::new(2.2, 0.0);
        let mut rough = 0u32;
        for tick in [6u64, 18, 30, 42] {
            render_at(h, tick, w, ht);
            let a = h.renderer.read_buffer(BufferView::Albedo);
            let mut prev = non_empty_surface_y(&a, 12, 23, 33) as i32;
            for x in 13..84 {
                let sy = non_empty_surface_y(&a, x, 23, 33) as i32;
                rough += (sy - prev).unsigned_abs();
                prev = sy;
            }
        }
        rough
    };
    let water_wind_rough = measure_wind_roughness(&mut h_water);
    let lava_wind_rough = measure_wind_roughness(&mut h_lava);
    assert!(
        water_wind_rough > lava_wind_rough + 20,
        "Water must chop far more under wind than viscous Lava ({water_wind_rough} vs {lava_wind_rough})"
    );

    // 3. Oil: dark slick surface with HIGHER specular gloss than Water catching dynamic light.
    let mut h_oil = make_pool(Material::Oil, OIL);
    draw_lit(&mut h_oil, 12);
    let oil_albedo = h_oil.renderer.read_buffer(BufferView::Albedo);
    let oil_gloss = h_oil.renderer.read_buffer(BufferView::Gloss);
    let oil_lit = h_oil.renderer.read_buffer(BufferView::Light);
    let oil_max_gloss = (14..82).map(|x| px(&oil_gloss, x, non_empty_surface_y(&oil_albedo, x, 24, 32))[0]).max().unwrap();
    let oil_surf_luma: u32 = (14..82).map(|x| luma(px(&oil_albedo, x, non_empty_surface_y(&oil_albedo, x, 24, 32)))).sum::<u32>() / 68;
    let oil_peak_lit = (24..72).map(|x| luma(px(&oil_lit, x, non_empty_surface_y(&oil_albedo, x, 24, 32)))).max().unwrap();
    assert!(
        oil_max_gloss > water_max_gloss + 35,
        "Oil must write higher specular gloss than Water ({oil_max_gloss} vs {water_max_gloss})"
    );
    assert!(oil_surf_luma < water_surf_luma / 2, "Oil surface must stay dark and slick ({oil_surf_luma} vs Water {water_surf_luma})");

    h_oil.renderer.settings.liquid_waves = 0.0;
    draw_lit(&mut h_oil, 12);
    let oil_flat_lit = h_oil.renderer.read_buffer(BufferView::Light);
    let oil_flat_peak = (24..72).map(|x| luma(px(&oil_flat_lit, x, 28))).max().unwrap();
    assert!(
        oil_peak_lit > oil_flat_peak + 20,
        "glossy Oil meniscus must catch bright dynamic light specular highlights ({oil_peak_lit} vs flat {oil_flat_peak})"
    );

    // 4. Acid: lively ripples plus animated effervescent surface fizz pops compared to an identical fizz=0 twin.
    let mut h_acid = make_pool(Material::Acid, ACID);
    let mut h_acid_flat_fizz = headless_scene(w, ht);
    {
        let t = h_acid_flat_fizz.world.create_terrain(w, ht, Vec2::ZERO, 10);
        let no_fizz = t
            .define_material(MaterialDef::new("FlatAcid", Phase::Liquid, 110).surface(LiquidSurface { fizz: 0.0, ..LiquidSurface::ACID }))
            .unwrap();
        t.generate_materials(|x, y| {
            if y >= 48 || ((x < 8 || x >= 88) && y >= 20) {
                Some((ROCK, Material::Rock))
            } else if (8..88).contains(&x) && (28..48).contains(&y) {
                Some((ACID, no_fizz))
            } else {
                None
            }
        });
    }

    let mut fizz_pop_positions_t1 = Vec::new();
    let mut fizz_pop_positions_t2 = Vec::new();
    for (idx, tick) in [10u64, 34].into_iter().enumerate() {
        render_at(&mut h_acid, tick, w, ht);
        render_at(&mut h_acid_flat_fizz, tick, w, ht);
        let a_fizz = h_acid.renderer.read_buffer(BufferView::Albedo);
        let a_plain = h_acid_flat_fizz.renderer.read_buffer(BufferView::Albedo);
        let out = if idx == 0 { &mut fizz_pop_positions_t1 } else { &mut fizz_pop_positions_t2 };
        for y in 27..34 {
            for x in 12..84 {
                let lf = luma(px(&a_fizz, x, y));
                let lp = luma(px(&a_plain, x, y));
                if lf > lp + 30 {
                    out.push((x, y));
                }
            }
        }
    }
    assert!(
        fizz_pop_positions_t1.len() >= 6 && fizz_pop_positions_t2.len() >= 6,
        "Acid must show visible effervescent fizz pops near the surface (t1={}, t2={})",
        fizz_pop_positions_t1.len(),
        fizz_pop_positions_t2.len()
    );
    assert_ne!(fizz_pop_positions_t1, fizz_pop_positions_t2, "Acid surface fizz pops must animate over time");

    // 5. Custom auto-derived glowing viscous liquid gets zero gloss and glowing surface automatically.
    let mut h_custom = headless_scene(w, ht);
    {
        let t = h_custom.world.create_terrain(w, ht, Vec2::ZERO, 10);
        let slag = t
            .define_material(MaterialDef { drag: 0.55, glow: 0.85, ..MaterialDef::new("Slag", Phase::Liquid, 200) })
            .unwrap();
        t.generate_materials(|x, y| {
            if y >= 48 || ((x < 8 || x >= 88) && y >= 20) {
                Some((ROCK, Material::Rock))
            } else if (8..88).contains(&x) && (28..48).contains(&y) {
                Some((LAVA, slag))
            } else {
                None
            }
        });
    }
    render_at(&mut h_custom, 12, w, ht);
    let slag_albedo = h_custom.renderer.read_buffer(BufferView::Albedo);
    let slag_gloss = h_custom.renderer.read_buffer(BufferView::Gloss);
    for x in 14..82 {
        let sy = non_empty_surface_y(&slag_albedo, x, 24, 32);
        assert_eq!(px(&slag_gloss, x, sy)[0], 0, "auto-derived glowing custom liquid must have zero gloss at x={x}");
    }
}

#[test]
fn per_material_impulse_speed_and_damping_differentiate_water_oil_and_lava() {
    let (w, ht) = (128u32, 64u32);
    let sample_ticks = [0u64, 8, 14, 22];

    let measure_material = |mat: Material, col: [u8; 4]| -> Vec<(u32, u32)> {
        let mut h = headless_scene(w, ht);
        let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            if y >= 48 || ((x < 8 || x >= 120) && y >= 20) {
                Some((ROCK, Material::Rock))
            } else if (8..120).contains(&x) && (28..48).contains(&y) {
                Some((col, mat))
            } else {
                None
            }
        });

        let mut calm_surfaces = Vec::new();
        for &tick in &sample_ticks {
            render_at(&mut h, tick, w, ht);
            let a = h.renderer.read_buffer(BufferView::Albedo);
            calm_surfaces.push((12..116).map(|x| non_empty_surface_y(&a, x, 22, 34) as i32).collect::<Vec<_>>());
        }

        // Emit identical strong Wave Impulse at pool center.
        h.world.wave(Vec2::new(64.0, 28.0), 3.6, 52.0);
        let no_bubbles = voidlith::sim::bubbles::Bubbles::default();
        let mut prev_tick = 0u64;
        let mut metrics = Vec::new();
        for (idx, &tick) in sample_ticks.iter().enumerate() {
            for _ in prev_tick..tick {
                h.world.waves.tick(&no_bubbles);
            }
            prev_tick = tick;
            render_at(&mut h, tick, w, ht);
            let a = h.renderer.read_buffer(BufferView::Albedo);
            let mut max_reach = 0u32;
            let mut disp_sum = 0u32;
            for (i, x) in (12..116u32).enumerate() {
                let sy = non_empty_surface_y(&a, x, 22, 34) as i32;
                let delta = (sy - calm_surfaces[idx][i]).unsigned_abs();
                if delta > 0 {
                    max_reach = max_reach.max(x.abs_diff(64));
                    disp_sum += delta;
                }
            }
            metrics.push((max_reach, disp_sum));
        }
        metrics
    };

    let water = measure_material(Material::Water, WATER);
    let oil = measure_material(Material::Oil, OIL);
    let lava = measure_material(Material::Lava, LAVA);

    // At tick 14: Water's impulse travels farther outward than viscous Oil and Lava.
    assert!(
        water[2].0 > lava[2].0 + 6,
        "at tick 14, Water wave front must reach farther than Lava (water={water:?}, lava={lava:?})"
    );
    assert!(
        water[2].0 > oil[2].0,
        "at tick 14, Water wave front must travel farther than Oil (water={water:?}, oil={oil:?})"
    );

    // At tick 22: Water is still actively rippling outward while heavily damped Lava has died out.
    assert!(water[3].1 > 0 && water[3].0 >= 18, "Water impulse must still be travelling at tick 22: {water:?}");
    assert_eq!(lava[3].1, 0, "heavily damped Lava impulse must have decayed by tick 22: {lava:?}");

    // Cumulative reactive wave energy over ticks 8, 14, 22 strictly orders Water > Oil > Lava.
    let energy = |m: &[(u32, u32)]| m[1].1 + m[2].1 + m[3].1;
    let (ew, eo, el) = (energy(&water), energy(&oil), energy(&lava));
    assert!(
        ew > eo && eo > el,
        "reactive impulse energy over time must order Water ({ew}) > Oil ({eo}) > Lava ({el}); water={water:?}, oil={oil:?}, lava={lava:?}"
    );
}

#[test]
fn wind_chop_with_gusts_freezes_on_pause_world_and_hitstop() {
    let mut cfg = Config::new("liquid-wind-gust-pause");
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 32, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, |ctx| {
        let t = ctx.world.create_terrain(96, 64, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            if y >= 48 || ((x < 8 || x >= 88) && y >= 22) {
                Some((ROCK, Material::Rock))
            } else if (8..88).contains(&x) && (28..48).contains(&y) {
                Some((WATER, Material::Water))
            } else {
                None
            }
        });
        PoolGame
    })
    .unwrap();
    h.engine.renderer.settings.wind = Vec2::new(2.2, 0.0);
    h.engine.renderer.settings.gust = 0.95;
    h.engine.renderer.settings.gust_speed = 0.08;

    for _ in 0..10 {
        h.step();
    }
    let at_10 = h.engine.renderer.read_final().2;

    for _ in 0..10 {
        h.step();
    }
    let at_20 = h.engine.renderer.read_final().2;
    let albedo_at_20 = h.engine.renderer.read_buffer(BufferView::Albedo).2;
    let normal_at_20 = h.engine.renderer.read_buffer(BufferView::Normal).2;
    assert_ne!(at_10, at_20, "gusting wind chop must animate while world is running");

    // Pause world: session tick advances (which would shift gust bands if g.tick were used),
    // yet Terrain Liquid wind chop must stay bit-identical across every tick while paused.
    let session_before = h.engine.time.tick;
    let world_before = h.engine.time.world_ticks();
    h.engine.time.pause_world(true);
    for step_i in 1..=20 {
        h.step();
        assert_eq!(h.engine.time.world_ticks(), world_before);
        assert_eq!(
            h.engine.renderer.read_final().2,
            at_20,
            "step {step_i}: gusting wind chop drifted during pause_world(true)"
        );
        assert_eq!(
            h.engine.renderer.read_buffer(BufferView::Albedo).2,
            albedo_at_20,
            "step {step_i}: albedo drifted during pause_world(true) with gust > 0"
        );
        assert_eq!(
            h.engine.renderer.read_buffer(BufferView::Normal).2,
            normal_at_20,
            "step {step_i}: normal drifted during pause_world(true) with gust > 0"
        );
    }
    assert!(h.engine.time.tick > session_before + 10, "session tick must keep advancing while paused");
    h.engine.time.pause_world(false);

    // Hitstop must likewise freeze gusting wind chop bit-identically.
    h.step();
    let before_hitstop = h.engine.renderer.read_final().2;
    h.engine.time.hitstop(10);
    for step_i in 1..=6 {
        h.step();
        assert_eq!(
            h.engine.renderer.read_final().2,
            before_hitstop,
            "step {step_i}: gusting wind chop drifted during hitstop"
        );
    }
}

#[test]
fn thin_2px_solid_basin_wall_blocks_large_radius_blast_impulse_at_distance() {
    use voidlith::world::WaveImpulse;

    let (w, ht) = (128u32, 64u32);
    let mut h = headless_scene(w, ht);
    let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
    t.generate_materials(|x, y| {
        // Two water basins at y=28..48 separated by a thin 2 px stone divider at x=60..62.
        if y >= 48 || ((x < 8 || x >= 120) && y >= 20) || ((60..62).contains(&x) && y >= 20) {
            Some((ROCK, Material::Rock))
        } else if (8..60).contains(&x) && (28..48).contains(&y) {
            Some((WATER, Material::Water))
        } else if (62..120).contains(&x) && (28..48).contains(&y) {
            Some((WATER, Material::Water))
        } else {
            None
        }
    });

    let sample_ticks = [0u64, 12, 24, 28, 34, 40];
    let mut calm_albedos = Vec::new();
    let mut calm_normals = Vec::new();
    for &tick in &sample_ticks {
        render_at(&mut h, tick, w, ht);
        calm_albedos.push(h.renderer.read_buffer(BufferView::Albedo));
        calm_normals.push(h.renderer.read_buffer(BufferView::Normal));
    }

    // Emit a strong blast-scale Wave Impulse in Basin A at x=20 (~40 px from the 2 px wall at x=60..62)
    // with radius=64.0 so its reach spans well across the divider into Basin B (x=62..84).
    h.world.waves.push(WaveImpulse {
        pos: Vec2::new(20.0, 28.0),
        amplitude: 4.0,
        speed: 1.55,
        wavelength: 14.0,
        radius: 64.0,
        age: 0.0,
        decay_ticks: 72.0,
        material: Material::Water.id(),
    });

    let no_bubbles = voidlith::sim::bubbles::Bubbles::default();
    let mut basin_a_crested = false;
    let mut basin_a_near_wall_shifted = false;
    let mut prev_tick = 0u64;
    for (idx, &tick) in sample_ticks.iter().enumerate() {
        for _ in prev_tick..tick {
            h.world.waves.tick(&no_bubbles);
        }
        prev_tick = tick;
        render_at(&mut h, tick, w, ht);
        let albedo = h.renderer.read_buffer(BufferView::Albedo);
        let normal = h.renderer.read_buffer(BufferView::Normal);

        // Basin A reacts strongly near the blast and still ripples near the 2 px wall (~30..38 px away).
        for x in 12..34 {
            let sy = surface_y_at(&albedo, x, 22, 34) as i32;
            if 28 - sy >= 2 {
                basin_a_crested = true;
            }
        }
        for x in 48..59 {
            let sy = surface_y_at(&albedo, x, 22, 34);
            let sy_calm = surface_y_at(&calm_albedos[idx], x, 22, 34);
            if sy != sy_calm {
                basin_a_near_wall_shifted = true;
            }
        }

        // Basin B right across the 2 px wall must remain completely undisturbed at every tick.
        for y in 22..36 {
            for x in 62..120 {
                assert_eq!(
                    px(&albedo, x, y),
                    px(&calm_albedos[idx], x, y),
                    "tick {tick} ({x},{y}): Basin B albedo changed across 2 px stone divider"
                );
                assert_eq!(
                    px(&normal, x, y),
                    px(&calm_normals[idx], x, y),
                    "tick {tick} ({x},{y}): Basin B normal changed across 2 px stone divider"
                );
            }
        }
    }
    assert!(basin_a_crested, "Basin A must visibly crest >= 2 px from the blast impulse");
    assert!(basin_a_near_wall_shifted, "blast impulse must reach Basin A's far side right up to the 2 px divider");
}

#[cfg(not(debug_assertions))]
#[test]
fn terrain_pool_with_64_active_wave_impulses_stays_within_gpu_frame_budget() {
    use voidlith::world::waves::{MAX_WAVES, WaveImpulse};

    let (w, ht) = (320u32, 180u32);
    let mut h = headless_scene(w, ht);
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.12, 0.14, 0.20);
    h.renderer.settings.wind = Vec2::new(1.5, 0.0);
    h.renderer.settings.gust = 0.6;
    h.renderer.settings.gpu_timings = true;

    let t = h.world.create_terrain(w, ht, Vec2::ZERO, 10);
    t.generate_materials(|x, y| {
        if y >= 164 || ((x < 12 || x >= 308) && y >= 72) {
            Some((ROCK, Material::Rock))
        } else if (12..308).contains(&x) && (92..164).contains(&y) {
            Some((WATER, Material::Water))
        } else {
            None
        }
    });

    for i in 0..MAX_WAVES {
        let x = 20.0 + (i as f32) * (280.0 / MAX_WAVES as f32);
        h.world.waves.push(WaveImpulse {
            pos: Vec2::new(x, 92.0),
            amplitude: 1.5 + (i % 3) as f32 * 0.75,
            speed: 1.25,
            wavelength: 12.0,
            radius: 48.0,
            age: (i % 16) as f32,
            decay_ticks: 10_000.0,
            material: Material::Water.id(),
        });
    }
    assert_eq!(h.world.waves.len(), MAX_WAVES);

    let no_bubbles = voidlith::sim::bubbles::Bubbles::default();
    let draw_frame = |h: &mut Headless, tick: u64| {
        h.world.waves.tick(&no_bubbles);
        h.renderer.set_time(tick, 0.0, 60.0);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(w as f32 * 0.5, ht as f32 * 0.5));
        f.light(Light::point(Vec2::new(160.0, 60.0), 160.0).color(Color::hex(0xffe0aa)).intensity(1.8).height(12.0));
        h.render();
    };

    // Warm-up.
    for tick in 0..20u64 {
        draw_frame(&mut h, tick);
    }
    h.renderer.flush_gpu_times();
    h.renderer.gpu_times.reset();

    const FRAMES: u64 = 100;
    let start = std::time::Instant::now();
    for i in 0..FRAMES {
        draw_frame(&mut h, 20 + i);
    }
    h.renderer.flush_gpu_times();
    let wall_ms = start.elapsed().as_secs_f64() * 1e3 / FRAMES as f64;
    let gpu_ms = h.renderer.gpu_times.mean_total_ms() as f64;

    assert_eq!(h.world.waves.len(), MAX_WAVES, "all 64 impulses must stay active for the full GPU benchmark");
    println!(
        "Terrain pool 320x180 with 64 active wave impulses + wind + lighting: wall {wall_ms:.3} ms/frame, GPU mean {gpu_ms:.4} ms/frame ({})",
        h.renderer.gpu_times
    );
    assert!(
        wall_ms < 4.0,
        "average frame render with 64 active wave impulses exceeded 4.0 ms budget: wall {wall_ms:.3} ms/frame (GPU {gpu_ms:.4} ms/frame)"
    );
}
