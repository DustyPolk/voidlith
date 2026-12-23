use voidlith::gfx::{BufferView, Gi};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::world::materials::MaterialDef;
use voidlith::world::terrain::Terrain;

const W: u32 = 160;
const H: u32 = 96;
const AMBIENT: Color = Color::linear(0.02, 0.02, 0.03);
const POOL: (i32, i32, i32) = (20, 140, 20);
const NARROW_POOL: (i32, i32, i32) = (68, 92, 20);

fn config() -> Config {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    cfg
}

#[derive(Copy, Clone, PartialEq)]
enum Pool {
    Dry,
    Of(Material),
    ClearWater,
}

fn fill(t: &mut Terrain, liquid: Option<Material>) {
    fill_span(t, liquid, POOL);
}

fn fill_span(t: &mut Terrain, liquid: Option<Material>, (left, right, top): (i32, i32, i32)) {
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32 - 8, y as i32 - 8);
        if y >= 80 || x < 6 || x >= W as i32 - 6 {
            return Some(([120, 110, 100, 255], Material::Rock));
        }
        let in_pool = (left..right).contains(&x) && (top..80).contains(&y);
        liquid.filter(|_| in_pool).map(|m| ([40, 110, 220, 1], m))
    });
}

fn room(ctx: &mut Ctx, pool: Pool) {
    room_with(ctx, pool, POOL);
}

fn room_with(ctx: &mut Ctx, pool: Pool, span: (i32, i32, i32)) {
    let s = &mut ctx.gfx.settings;
    s.lighting = true;
    s.ambient = AMBIENT;
    s.emissive_scale = 0.0;
    s.gi = Gi::Off;
    (s.sky_top, s.sky_bottom) = (Color::BLACK, Color::BLACK);
    let t = ctx.world.create_terrain(W + 16, H + 16, Vec2::new(-8.0, -8.0), 10);
    let liquid = match pool {
        Pool::Dry => None,
        Pool::Of(m) => Some(m),
        Pool::ClearWater => Some(Material::Water),
    };
    fill_span(t, liquid, span);
    if pool == Pool::ClearWater {
        let water = *t.material_def(Material::Water);
        assert!(t.redefine_material(Material::Water, MaterialDef { light_absorb: [0.0; 3], ..water }));
    }
    t.generate_back(|_, _| Some([180, 180, 190]));
}

#[derive(Clone)]
struct Lamp;

fn lamp_at(pool: Pool, at: Vec2, intensity: f32) -> impl Fn(&mut Ctx) -> Lamp {
    move |ctx| {
        room(ctx, pool);
        ctx.lights.place(Light::point(at, 70.0).color(Color::WHITE).intensity(intensity)).unwrap();
        Lamp
    }
}

impl Game for Lamp {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
}

fn game(pool: Pool, lamp: Vec2) -> HeadlessGame<Lamp> {
    dim_game(pool, lamp, 0.9)
}

fn dim_game(pool: Pool, lamp: Vec2, intensity: f32) -> HeadlessGame<Lamp> {
    let mut h = HeadlessGame::new(&config(), 1, lamp_at(pool, lamp, intensity)).unwrap();
    h.step();
    h
}

fn lit(h: &HeadlessGame<impl Game>, p: Vec2) -> Color {
    let c = h.engine.light_at(p);
    Color::linear(c.r - AMBIENT.r, c.g - AMBIENT.g, c.b - AMBIENT.b)
}

const DEEP_LAMP: Vec2 = Vec2::new(80.0, 62.0);

#[test]
fn light_at_under_water_is_lower() {
    let (wet, dry) = (game(Pool::Of(Material::Water), DEEP_LAMP), game(Pool::Dry, DEEP_LAMP));
    let p = DEEP_LAMP - Vec2::new(16.0, 0.0);
    let (w, d) = (lit(&wet, p), lit(&dry, p));
    let share = w.luma() / d.luma();
    assert!((0.3..0.8).contains(&share), "16 pixels of water leave {share} of the light");
    std::fs::create_dir_all("target/shots/83e").unwrap();
    wet.save_final("target/shots/83e/lamp_under_water.png").unwrap();
    dry.save_final("target/shots/83e/lamp_dry.png").unwrap();
}

#[test]
fn water_takes_red_before_blue() {
    let (wet, dry) = (game(Pool::Of(Material::Water), DEEP_LAMP), game(Pool::Dry, DEEP_LAMP));
    let p = DEEP_LAMP - Vec2::new(32.0, 0.0);
    let (w, d) = (lit(&wet, p), lit(&dry, p));
    let (r, g, b) = (w.r / d.r, w.g / d.g, w.b / d.b);
    assert!(r < g && g < b, "shares of red, green and blue: {r} {g} {b}");
}

#[test]
fn deeper_water_dims_more() {
    let lamp = Vec2::new(80.0, 14.0);
    let (wet, dry) = (game(Pool::Of(Material::Water), lamp), game(Pool::Dry, lamp));
    let mut last = f32::MAX;
    for depth in [8.0, 16.0, 32.0, 56.0] {
        let p = lamp + Vec2::new(0.0, depth);
        let share = lit(&wet, p).luma() / lit(&dry, p).luma();
        assert!(share < last, "at {depth}: {share} after {last}");
        last = share;
    }
}

#[test]
fn oil_dims_more_than_water_and_acid_goes_green() {
    let p = DEEP_LAMP - Vec2::new(24.0, 0.0);
    let share = |pool| lit(&game(pool, DEEP_LAMP), p);
    let (water, oil, acid, dry) = (share(Pool::Of(Material::Water)), share(Pool::Of(Material::Oil)), share(Pool::Of(Material::Acid)), share(Pool::Dry));
    assert!(oil.luma() < water.luma(), "oil {} against water {}", oil.luma(), water.luma());
    assert!(acid.g / dry.g > acid.r / dry.r && acid.g / dry.g > acid.b / dry.b, "acid keeps its green: {acid:?} against {dry:?}");
}

#[derive(Clone)]
struct Sun;

fn sun(pool: Pool) -> impl Fn(&mut Ctx) -> Sun {
    move |ctx| {
        room(ctx, pool);
        ctx.lights.place(Light::directional(Vec2::Y).color(Color::WHITE).intensity(0.8).shadow(Shadow::Soft(8.0))).unwrap();
        Sun
    }
}

impl Game for Sun {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
}

#[test]
fn sunlight_dims_under_a_pool() {
    let mut h = HeadlessGame::new(&config(), 1, sun(Pool::Of(Material::Water))).unwrap();
    h.step();
    h.save_final("target/shots/83e/sun_into_pool.png").unwrap();
    let (under, beside) = (lit(&h, Vec2::new(80.0, 70.0)), lit(&h, Vec2::new(12.0, 70.0)));
    assert!(beside.luma() > 0.5, "the dry floor is lit: {beside:?}");
    assert!(under.luma() < beside.luma() * 0.5, "under 50 pixels of water: {under:?} against {beside:?}");
    assert!(under.r < under.b, "and bluer");
}

#[test]
fn a_drained_pool_reads_as_the_dry_room() {
    let wet = game(Pool::Of(Material::Water), DEEP_LAMP);
    let dry = game(Pool::Dry, DEEP_LAMP);
    let mut h = wet;
    fill(h.engine.world.terrain.as_mut().unwrap(), None);
    let p = DEEP_LAMP - Vec2::new(16.0, 0.0);
    assert!(((lit(&h, p).luma() / lit(&dry, p).luma()) - 1.0).abs() < 0.01);
}

#[test]
fn lava_light_is_unchanged() {
    let (lava, dry) = (game(Pool::Of(Material::Lava), DEEP_LAMP), game(Pool::Dry, DEEP_LAMP));
    let p = DEEP_LAMP - Vec2::new(24.0, 0.0);
    assert!((lit(&lava, p).luma() - lit(&dry, p).luma()).abs() < 1e-5);
}

#[derive(Clone)]
struct Glowing;

impl Game for Glowing {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    }
}

fn glowing(pool: Pool) -> HeadlessGame<Glowing> {
    let mut h = HeadlessGame::new(&config(), 1, move |ctx: &mut Ctx| {
        room(ctx, pool);
        ctx.gfx.settings.emissive_scale = 1.0;
        let t = ctx.world.terrain.as_mut().unwrap();
        for (x, y) in (10..14u32).flat_map(|x| (46..50u32).map(move |y| (x, y))) {
            t.remake_pixel(x + 8, y + 8, Some(([255, 200, 120, 40], Material::Rock)));
        }
        Glowing
    })
    .unwrap();
    h.step();
    h
}

#[test]
fn glow_across_water_is_dimmed_as_light_at_dims_a_lamp() {
    let (wet, dry) = (glowing(Pool::Of(Material::Water)), glowing(Pool::Dry));
    let p = Vec2::new(70.0, 48.0);
    let (w, d) = (lit(&wet, p), lit(&dry, p));
    assert!(d.luma() > 1e-4, "the glow reaches the point through air: {d:?}");
    let middle = Vec2::new(12.0, 48.0);
    let end = p + (middle - p) * (1.0 - (8f32.sqrt() + 1.0) / p.distance(middle));
    let t = wet.engine.world.transmittance_between(p, end);
    let got = [w.r / d.r, w.g / d.g, w.b / d.b];
    for i in 0..3 {
        assert!((got[i] - t[i]).abs() < 1e-3, "channel {i}: the glow keeps {got:?}, the line {t:?}");
    }
    assert!(t[0] < t[2] && t[2] < 0.9, "50 pixels of water take red first: {t:?}");
}

fn drawn(h: &HeadlessGame<impl Game>, p: Vec2) -> [f32; 3] {
    let (w, _, px) = h.engine.renderer.read_buffer(BufferView::Light);
    assert_eq!(w, W, "the buffer is the view, without the guard");
    let i = ((p.y as u32 * w + p.x as u32) * 4) as usize;
    let linear = |b: u8| {
        let c = b as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    [linear(px[i]), linear(px[i + 1]), linear(px[i + 2])]
}

/// The share of the light the picture keeps at five points left of `lamp`, against a
/// pool of clear water, and the share `light_at` keeps there, for each channel.
fn shares(h: &HeadlessGame<Lamp>, clear: &HeadlessGame<Lamp>, lamp: Vec2) -> Vec<([f32; 3], [f32; 3])> {
    let ambient = drawn(clear, Vec2::new(10.0, 70.0));
    [4.0, 12.0, 20.0, 28.0, 40.0]
        .map(|dx| {
            let p = lamp - Vec2::new(dx, 0.0);
            let (w, c) = (drawn(h, p), drawn(clear, p));
            let gpu = std::array::from_fn(|i| (w[i] - ambient[i]) / (c[i] - ambient[i]));
            let (cw, cc) = (lit(h, p), lit(clear, p));
            (gpu, [cw.r / cc.r, cw.g / cc.g, cw.b / cc.b])
        })
        .to_vec()
}

fn assert_picture_agrees(h: &HeadlessGame<Lamp>, clear: &HeadlessGame<Lamp>, lamp: Vec2) {
    for (gpu, cpu) in shares(h, clear, lamp) {
        for i in 0..3 {
            assert!((gpu[i] - cpu[i]).abs() < 0.10, "channel {i}: the picture keeps {gpu:?} of the light, light_at {cpu:?}");
        }
    }
}

#[test]
fn light_at_matches_the_light_buffer_in_water() {
    let lamp = Vec2::new(80.0, 50.0);
    let (wet, clear) = (dim_game(Pool::Of(Material::Water), lamp, 0.3), dim_game(Pool::ClearWater, lamp, 0.3));
    wet.save_final("target/shots/83e/lamp_in_pool.png").unwrap();
    assert_picture_agrees(&wet, &clear, lamp);
}

#[test]
fn the_picture_follows_liquid_that_comes_and_goes_after_the_first_frame() {
    let lamp = Vec2::new(80.0, 50.0);
    let water = Some(([40, 110, 220, 1], Material::Water));
    let pool = |t: &mut Terrain, pixel: Option<([u8; 4], Material)>| {
        for (x, y) in (POOL.0..POOL.1).flat_map(|x| (POOL.2..80).map(move |y| (x, y))) {
            t.remake_pixel((x + 8) as u32, (y + 8) as u32, pixel);
        }
    };
    let stepped = |start, changes: &[&dyn Fn(&mut Terrain)]| {
        let mut h = dim_game(start, lamp, 0.3);
        for change in changes {
            change(h.engine.world.terrain.as_mut().unwrap());
            h.step();
        }
        h
    };
    let clear = stepped(Pool::ClearWater, &[&|_| {}, &|_| {}]);
    // A drop of water far from the lamp makes the terrain dim light a frame before the pool
    // is poured, so only the changed pixels tell the light pass where the pool is.
    let poured = stepped(Pool::Dry, &[&|t| t.remake_pixel(150, 87, water), &|t| pool(t, water)]);
    let redefined = stepped(
        Pool::ClearWater,
        &[&|_| {}, &|t| {
            let water = *t.material_def(Material::Water);
            assert!(t.redefine_material(Material::Water, MaterialDef { light_absorb: [0.06, 0.03, 0.012], ..water }));
        }],
    );
    let drained = stepped(Pool::Of(Material::Water), &[&|_| {}, &|t| pool(t, None)]);
    for h in [&poured, &redefined] {
        assert!(shares(h, &clear, lamp).iter().all(|(_, cpu)| cpu[0] < 0.9), "the water dims what light_at reads");
        assert_picture_agrees(h, &clear, lamp);
    }
    for (gpu, _) in shares(&drained, &clear, lamp) {
        assert!(gpu.iter().all(|&k| (k - 1.0).abs() < 0.02), "a drained pool keeps all the light: {gpu:?}");
    }
}

fn microseconds_a_reading(pool: Pool, lamp: Vec2) -> f64 {
    let mut h = game(pool, lamp);
    h.engine.lights.clear();
    let p = lamp - Vec2::new(32.0, 0.0);
    for i in 0..64 {
        let at = lamp + Vec2::from_angle(i as f32 * 0.4) * 4.0;
        h.engine.lights.place(Light::point(at, 60.0).shadow(Shadow::Soft(8.0))).unwrap();
    }
    let mut sum = 0.0;
    let mut batch = |n: u32| {
        let start = std::time::Instant::now();
        for i in 0..n {
            sum += h.engine.light_at(p + Vec2::new((i % 3) as f32, 0.0)).luma();
        }
        start.elapsed().as_secs_f64() * 1e6 / n as f64
    };
    batch(500);
    let mut times: Vec<f64> = (0..5).map(|_| batch(1_000)).collect();
    times.sort_by(f64::total_cmp);
    assert!(sum > 0.0);
    times[2]
}

#[test]
fn one_reading_through_32_pixels_of_water() {
    let lamp = Vec2::new(80.0, 62.0);
    let (mut dry, mut wet) = (Vec::new(), Vec::new());
    for _ in 0..3 {
        dry.push(microseconds_a_reading(Pool::Dry, lamp));
        wet.push(microseconds_a_reading(Pool::Of(Material::Water), lamp));
    }
    println!("light_at with 64 lights, rays of about 32 pixels: dry {dry:.2?} µs a call, through water {wet:.2?}");
}

fn lava_fall(pool: Pool, also: impl Fn(&mut Terrain) + Send + Sync + 'static) -> HeadlessGame<Glowing> {
    lit_by_lava(pool, NARROW_POOL, 10..80, 0.8, also)
}

fn lit_by_lava(pool: Pool, span: (i32, i32, i32), lava_rows: std::ops::Range<u32>, bounce: f32, also: impl Fn(&mut Terrain) + Send + Sync + 'static) -> HeadlessGame<Glowing> {
    let mut h = HeadlessGame::new(&config(), 1, move |ctx: &mut Ctx| {
        room_with(ctx, pool, span);
        let s = &mut ctx.gfx.settings;
        s.ambient = Color::BLACK;
        s.emissive_scale = 1.0;
        s.gi = Gi::RadianceCascades { cascades: 5, interval: 1.0, strength: 3.0, bounce };
        let t = ctx.world.terrain.as_mut().unwrap();
        for (x, y) in (12..16u32).flat_map(|x| lava_rows.clone().map(move |y| (x, y))) {
            t.remake_pixel(x + 8, y + 8, Some(([240, 100, 30, 1], Material::Lava)));
        }
        also(t);
        Glowing
    })
    .unwrap();
    h.step();
    h
}

const PAST_THE_POOL: Vec2 = Vec2::new(120.0, 50.0);

fn luma([r, g, b]: [f32; 3]) -> f32 {
    Color::linear(r, g, b).luma()
}

#[test]
fn gi_light_through_water_is_lower() {
    let (wet, dry) = (lava_fall(Pool::Of(Material::Water), |_| {}), lava_fall(Pool::Dry, |_| {}));
    std::fs::create_dir_all("target/shots/83e").unwrap();
    wet.save_final("target/shots/83e/gi_under_water.png").unwrap();
    dry.save_final("target/shots/83e/gi_dry.png").unwrap();
    let (w, d) = (drawn(&wet, PAST_THE_POOL), drawn(&dry, PAST_THE_POOL));
    let share = luma(w) / luma(d);
    assert!((0.2..0.8).contains(&share), "24 pixels of water leave {share} of the lava's light: {w:?} of {d:?}");
    assert!(w[0] / d[0] < w[1] / d[1], "and take its red before its green: {w:?} of {d:?}");
    let before = Vec2::new(40.0, 50.0);
    let (w, d) = (drawn(&wet, before), drawn(&dry, before));
    assert!((luma(w) / luma(d) - 1.0).abs() < 0.05, "the light that crosses no water is as it was: {w:?} against {d:?}");
}

#[test]
fn gi_is_unchanged_with_no_liquid() {
    let light = |h: &HeadlessGame<Glowing>| h.engine.renderer.read_buffer(BufferView::Light).2;
    let dims = |h: &HeadlessGame<Glowing>| h.engine.world.terrain.as_ref().unwrap().dims_light();
    fn clear(t: &mut Terrain) {
        let water = *t.material_def(Material::Water);
        assert!(t.redefine_material(Material::Water, MaterialDef { light_absorb: [0.0; 3], ..water }));
    }
    fn sealed_under_the_floor(t: &mut Terrain) {
        for (x, y) in (20..140u32).flat_map(|x| (82..88u32).map(move |y| (x, y))) {
            t.remake_pixel(x + 8, y + 8, Some(([40, 110, 220, 1], Material::Water)));
        }
    }
    let (sealed, sealed_clear) = (lava_fall(Pool::Dry, sealed_under_the_floor), lava_fall(Pool::Dry, |t| {
        sealed_under_the_floor(t);
        clear(t);
    }));
    assert!(dims(&sealed) && !dims(&sealed_clear), "only the first holds a liquid that takes light away");
    assert!(light(&sealed) == light(&sealed_clear), "water that no light crosses changes the light");
    let (clear_pool, dry) = (lava_fall(Pool::ClearWater, |_| {}), lava_fall(Pool::Dry, |_| {}));
    assert!(!dims(&clear_pool));
    assert_eq!(drawn(&clear_pool, PAST_THE_POOL), drawn(&dry, PAST_THE_POOL), "water that takes no light dims none");
}

#[test]
fn gi_light_well_over_a_lake_is_as_over_a_dry_floor() {
    const LAKE_TOP: i32 = 50;
    let lake = |pool| lit_by_lava(pool, (20, W as i32 - 6, LAKE_TOP), 10..40, 0.0, |_| {});
    let (wet, dry) = (lake(Pool::Of(Material::Water)), lake(Pool::ClearWater));
    let byte = |h: &HeadlessGame<Glowing>, x: i32, y: i32| h.engine.renderer.read_buffer(BufferView::Light).2[((y as u32 * W + x as u32) * 4) as usize];
    let mut worst = 0;
    for x in [40, 70, 100, 130, 150] {
        for above in [1, 2, 3, 5, 8, 12, 16, 24] {
            let (w, d) = (byte(&wet, x, LAKE_TOP - above), byte(&dry, x, LAKE_TOP - above));
            println!("x {x}, {above} px over the lake: {w} wet, {d} dry");
            if above >= 8 {
                worst = worst.max(w.abs_diff(d));
            }
        }
    }
    assert!(worst <= 1, "light that crosses no water is dimmed 8 px and more over the lake by up to {worst} of 255");
}

#[test]
fn gi_light_through_oil_is_lower_than_through_water() {
    let past = |pool| luma(drawn(&lava_fall(pool, |_| {}), PAST_THE_POOL));
    let (oil, water, dry) = (past(Pool::Of(Material::Oil)), past(Pool::Of(Material::Water)), past(Pool::Dry));
    assert!(oil < water && water < dry, "oil {oil}, water {water}, dry {dry}");
}
