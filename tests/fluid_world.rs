use voidlith::gfx::fluid::{FluidSettings, FluidState};
use voidlith::headless::{Headless, skip_without_gpu};
use voidlith::prelude::*;
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::events::MaterialEvent;
use voidlith::world::materials::{Fire, MaterialDef};

const W: u32 = 160;
const H: u32 = 96;
const GUARD: u32 = 8;
const FLOOR: u32 = 72;
const BLOCK_TOP: u32 = 60;
const LEVEL: BlockTops = BlockTops { even_columns: BLOCK_TOP, odd_columns: BLOCK_TOP };
const BLOCK: std::ops::Range<u32> = 68..92;
const BLOCK_X: f32 = 80.0;

#[derive(Copy, Clone, Debug)]
struct BlockTops {
    even_columns: u32,
    odd_columns: u32,
}

impl BlockTops {
    fn of_column(self, x: u32) -> u32 {
        if x % 2 == 0 { self.even_columns } else { self.odd_columns }
    }
}

fn scene(fluid: Option<FluidSettings>, tops: BlockTops) -> Headless {
    let cfg = GfxConfig { virtual_size: (W, H), guard: GUARD, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let s = &mut h.renderer.settings;
    (s.lighting, s.fluid) = (false, fluid);
    (s.sky_top, s.sky_bottom) = (Color::hex(0x29304a), Color::hex(0x5d6b8a));
    let t = h.world.create_terrain(W, H, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, FLOOR..) => Some(([90, 80, 70, 255], Material::Rock)),
        (x, y) if BLOCK.contains(&x) && y >= tops.of_column(x) => Some(([120, 84, 50, 255], Material::Wood)),
        _ => None,
    });
    h
}

fn ignite(h: &mut Headless, tops: BlockTops) {
    let lit = h.world.terrain.as_mut().unwrap().ignite_circle(Vec2::new(BLOCK_X, 66.0), 20.0);
    let wood: u32 = BLOCK.map(|x| FLOOR - tops.of_column(x)).sum();
    assert_eq!(lit, wood, "the whole block caught");
}

fn frame(h: &mut Headless, tick: u64) {
    h.renderer.set_time(tick, 0.0, 60.0);
    h.renderer.sim_steps = 1;
    h.renderer.begin_frame().camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    h.render();
}

fn run(h: &mut Headless, ticks: u64) {
    for tick in 0..ticks {
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        frame(h, tick);
    }
}

fn total(s: &FluidState) -> f32 {
    s.dye.iter().map(|d| d[0]).sum()
}

fn mean_x_above_row(s: &FluidState, row: u32) -> f32 {
    let (mut sum, mut weight) = (0.0, 0.0);
    for (i, d) in s.dye.iter().enumerate() {
        let (cx, cy) = (i as u32 % s.size.0, i as u32 / s.size.0);
        if ((cy + 1) * s.scale) as i32 - GUARD as i32 <= row as i32 {
            sum += d[0] * ((cx as f32 + 0.5) * s.scale as f32 - GUARD as f32);
            weight += d[0];
        }
    }
    sum / weight
}

fn burn(settings: FluidSettings, wind: f32, ticks: u64, snapshot: Option<&str>) -> FluidState {
    let mut h = scene(Some(settings), LEVEL);
    h.renderer.settings.wind = Vec2::new(wind, 0.0);
    ignite(&mut h, LEVEL);
    run(&mut h, ticks);
    if let Some(snapshot) = snapshot {
        std::fs::create_dir_all("target/shots/83f").unwrap();
        h.save_final(format!("target/shots/83f/{snapshot}.png")).unwrap();
    }
    h.renderer.read_fluid().unwrap()
}

#[test]
fn burning_terrain_smokes_and_the_wind_bends_it() {
    if skip_without_gpu() {
        return;
    }
    let settings = FluidSettings::default();
    let still = burn(settings, 0.0, 120, Some("smoke_still"));
    let windy = burn(settings, 0.5, 120, Some("smoke_wind"));
    let upwind = burn(settings, -0.5, 120, None);
    let (still_x, windy_x, upwind_x) = (mean_x_above_row(&still, BLOCK_TOP), mean_x_above_row(&windy, BLOCK_TOP), mean_x_above_row(&upwind, BLOCK_TOP));
    println!("dye {:.1} still, {:.1} in wind; mean x {still_x:.1} still, {windy_x:.1} in a wind of 0.5, {upwind_x:.1} in a wind of -0.5", total(&still), total(&windy));
    assert!(total(&still) > 20.0, "the fire fed the fluid: {}", total(&still));
    assert!((still_x - BLOCK_X).abs() < 4.0, "in still air the smoke rises over the block: {still_x}");
    assert!(windy_x > still_x + 8.0, "the wind carries the smoke downwind: {windy_x} against {still_x}");
    assert!(upwind_x < still_x - 8.0, "and the other way in the other wind: {upwind_x} against {still_x}");
    let hot = still.dye.iter().map(|d| d[1]).fold(0.0, f32::max);
    assert!(hot > 0.0, "the fire fed heat as well as smoke");

    let unmoved = burn(FluidSettings { wind: 0.0, ..settings }, 0.5, 120, None);
    let unmoved_x = mean_x_above_row(&unmoved, BLOCK_TOP);
    assert!((unmoved_x - still_x).abs() < 2.0, "a fluid with `wind` 0 is out of the wind: {unmoved_x} against {still_x}");

    let endless = burn(settings, f32::INFINITY, 20, None);
    assert!(endless.dye.iter().flatten().chain(endless.velocity.iter().flatten()).all(|v| v.is_finite()), "a wind without end leaves every number of the fluid finite");
    assert!(total(&endless) > 0.0, "and the fire still feeds it");
}

#[test]
fn a_step_feeds_one_measure_of_smoke_for_each_flame_under_the_sky() {
    if skip_without_gpu() {
        return;
    }
    let fire = Fire::default();
    let expected = BLOCK.len() as f32 * fire.fluid_smoke;
    let tops = |even_columns, odd_columns| BlockTops { even_columns, odd_columns };
    let cases = [
        ("level, on an even line", LEVEL),
        ("level, on an odd line", tops(BLOCK_TOP + 1, BLOCK_TOP + 1)),
        ("pits two deep", tops(BLOCK_TOP + 2, BLOCK_TOP)),
        ("pits two deep from an odd line", tops(BLOCK_TOP + 3, BLOCK_TOP + 1)),
        ("pits three deep in the odd columns", tops(BLOCK_TOP, BLOCK_TOP + 3)),
    ];
    for (half, (case, tops)) in cases.iter().flat_map(|&case| [(false, case), (true, case)]) {
        let mut h = scene(Some(FluidSettings { half, ..Default::default() }), tops);
        ignite(&mut h, tops);
        frame(&mut h, 0);
        let state = h.renderer.read_fluid().unwrap();
        let pixels = (state.scale * state.scale) as f32;
        let (smoke, heat) = (total(&state) * pixels, state.dye.iter().map(|d| d[1]).sum::<f32>() * pixels);
        println!("half {half}, {case}: smoke {smoke:.4}, heat {heat:.4}");
        assert!((smoke - expected).abs() < expected * 0.01, "half {half}, {case}, {tops:?}: {smoke} of smoke against {expected}");
        assert!((heat - expected * fire.fluid_heat / fire.fluid_smoke).abs() < expected * 0.01, "half {half}, {case}, {tops:?}: {heat} of heat");
    }
}

#[test]
fn no_fire_adds_no_dye() {
    if skip_without_gpu() {
        return;
    }
    let mut h = scene(Some(FluidSettings::default()), LEVEL);
    h.renderer.settings.wind = Vec2::new(0.5, 0.0);
    run(&mut h, 60);
    let state = h.renderer.read_fluid().unwrap();
    assert_eq!(total(&state), 0.0, "wood that does not burn feeds nothing");
    assert!(state.dye.iter().all(|d| d[1] == 0.0), "and no heat");

    let mut h = scene(Some(FluidSettings::default()), LEVEL);
    let t = h.world.terrain.as_mut().unwrap();
    let rock = *t.material_def(Material::Rock);
    assert!(t.redefine_material(Material::Rock, MaterialDef { burn_heat: 60, ..rock }));
    frame(&mut h, 0);
    assert_eq!(total(&h.renderer.read_fluid().unwrap()), 0.0, "the open sky is no flame where rock is made to burn");
}

#[test]
fn fluid_off_costs_no_pass() {
    if skip_without_gpu() {
        return;
    }
    let mut h = scene(None, LEVEL);
    h.renderer.settings.gpu_timings = true;
    ignite(&mut h, LEVEL);
    run(&mut h, 30);
    assert!(h.renderer.read_fluid().is_none());
    h.renderer.flush_gpu_times();
    let fluid = h.renderer.gpu_times.passes().iter().find(|p| p.name == "fluid").unwrap();
    assert_eq!(fluid.mean_ms, 0.0, "no fluid pass ran over the burning block");

    let mut h = wet_scene(FluidSettings::default(), |x, y| match (x, y) {
        (_, FLOOR..) => Some(Material::Rock),
        (..40, 30..) => Some(Material::Water),
        _ => None,
    });
    h.renderer.settings.fluid = None;
    run(&mut h, 30);
    assert!(h.world.terrain.as_ref().unwrap().events().total(MaterialEvent::Flowed) > 0, "the water flows");
    assert_eq!(h.renderer.fluid_flow_uploads(), 0, "and with the fluid off, where it went is not uploaded");
}

#[test]
fn fluid_smoke_zero_adds_nothing() {
    if skip_without_gpu() {
        return;
    }
    let mut h = scene(Some(FluidSettings::default()), LEVEL);
    let fire = &mut h.world.terrain.as_mut().unwrap().fire;
    (fire.fluid_smoke, fire.fluid_heat) = (0.0, 0.0);
    ignite(&mut h, LEVEL);
    run(&mut h, 60);
    let state = h.renderer.read_fluid().unwrap();
    assert!(state.dye.iter().all(|d| d[0] == 0.0 && d[1] == 0.0), "a fire that feeds nothing leaves the fluid empty");

    let mut h = scene(Some(FluidSettings::default()), LEVEL);
    h.world.terrain.as_mut().unwrap().fire.fluid_heat = 0.0;
    ignite(&mut h, LEVEL);
    run(&mut h, 60);
    let state = h.renderer.read_fluid().unwrap();
    assert!(total(&state) > 0.0 && state.dye.iter().all(|d| d[1] == 0.0), "smoke alone is cold");
}

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];

/// A scene of rock and water laid out by `at`, with no fire.
fn wet_scene(fluid: FluidSettings, at: impl Fn(u32, u32) -> Option<Material>) -> Headless {
    let mut h = scene(Some(fluid), LEVEL);
    h.world.terrain.as_mut().unwrap().generate_materials(|x, y| at(x, y).map(|m| (if m == Material::Water { WATER } else { ROCK }, m)));
    h
}

/// Runs `ticks` ticks of the materials and the fluid, with cold dye laid in a row of puffs at
/// `y` from `x0` to `x1` in the first frame.
fn run_with_smoke(h: &mut Headless, ticks: u64, y: f32, (x0, x1): (f32, f32)) {
    for tick in 0..ticks {
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        h.renderer.set_time(tick, 0.0, 60.0);
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        if tick == 0 {
            for i in 0..=12 {
                f.fluid_emit(Vec2::new(x0 + (x1 - x0) * i as f32 / 12.0, y), [1.0, 0.0, 0.0, 0.0], 6.0);
            }
        }
        drop(f);
        h.render();
    }
}

/// Water let go from a tank at one end of the floor floods along it under a row of smoke.
fn flood(push: f32, to_the_right: bool, snapshot: Option<&str>) -> FluidState {
    let tank = |x: u32| if to_the_right { x < 40 } else { x >= W - 40 };
    let mut h = wet_scene(FluidSettings { liquid_push: push, ..Default::default() }, |x, y| match (x, y) {
        (_, FLOOR..) => Some(Material::Rock),
        (x, 30..) if tank(x) => Some(Material::Water),
        _ => None,
    });
    run_with_smoke(&mut h, 90, 62.0, (50.0, 110.0));
    if let Some(snapshot) = snapshot {
        std::fs::create_dir_all("target/shots/83f").unwrap();
        h.save_final(format!("target/shots/83f/{snapshot}.png")).unwrap();
    }
    assert!(h.renderer.fluid_flow_uploads() > 0, "the flood's flow reached the graphics card");
    h.renderer.read_fluid().unwrap()
}

fn mean_x(s: &FluidState) -> f32 {
    mean_x_above_row(s, H)
}

#[test]
fn moving_liquid_pushes_the_fluid() {
    if skip_without_gpu() {
        return;
    }
    let push = FluidSettings::default().liquid_push;
    let (right, right_unpushed) = (flood(push, true, Some("flood_push")), flood(0.0, true, None));
    let (left, left_unpushed) = (flood(push, false, None), flood(0.0, false, None));
    let (dx_right, dx_left) = (mean_x(&right) - mean_x(&right_unpushed), mean_x(&left) - mean_x(&left_unpushed));
    println!("the smoke's mean x moves {dx_right:.1} over a flood to the right and {dx_left:.1} over one to the left; dye {:.1} and {:.1}", total(&right), total(&left));
    assert!(dx_right > 6.0, "a flood to the right carries the smoke right: {dx_right}");
    assert!(dx_left < -6.0, "and one to the left carries it left: {dx_left}");
    assert!((dx_right + dx_left).abs() < 0.15 * dx_right, "by about as much each way: {dx_right} and {dx_left}");
    assert!(right.dye.iter().flatten().chain(right.velocity.iter().flatten()).all(|v| v.is_finite()));

    let waterfall = |push: f32, snapshot: &str| {
        let mut h = wet_scene(FluidSettings { liquid_push: push, ..Default::default() }, |x, y| match (x, y) {
            (_, FLOOR..) => Some(Material::Rock),
            (..100, 44..48) => Some(Material::Rock),
            (..30, 12..44) => Some(Material::Water),
            _ => None,
        });
        run_with_smoke(&mut h, 120, 36.0, (60.0, 140.0));
        h.save_final(format!("target/shots/83f/{snapshot}.png")).unwrap();
        mean_x(&h.renderer.read_fluid().unwrap())
    };
    let (pushed, unpushed) = (waterfall(push, "waterfall_push"), waterfall(0.0, "waterfall_no_push"));
    println!("over the waterfall the smoke's mean x is {pushed:.1}, and {unpushed:.1} with no push");
    assert!(pushed > unpushed + 6.0, "the channel carries the smoke along: {pushed} against {unpushed}");
}

#[test]
fn still_liquid_pushes_nothing() {
    if skip_without_gpu() {
        return;
    }
    let pool = |x: u32, y: u32| match (x, y) {
        (_, FLOOR..) => Some(Material::Rock),
        (38..40 | 120..122, 56..) => Some(Material::Rock),
        (40..120, 56..) => Some(Material::Water),
        _ => None,
    };
    let still = |push: f32| {
        let mut h = wet_scene(FluidSettings { liquid_push: push, ..Default::default() }, pool);
        run_with_smoke(&mut h, 120, 48.0, (40.0, 120.0));
        (h.renderer.read_fluid().unwrap(), h.renderer.fluid_flow_uploads())
    };
    let ((pushed, uploads), (unpushed, _)) = (still(FluidSettings::default().liquid_push), still(0.0));
    assert_eq!(uploads, 0, "a still pool uploads no flow");
    assert!(total(&pushed) > 10.0);
    assert_eq!(pushed.dye, unpushed.dye, "the smoke over a still pool moves as with no push at all");
    assert_eq!(pushed.velocity, unpushed.velocity);
}

#[test]
fn smoke_stops_at_a_water_surface() {
    if skip_without_gpu() {
        return;
    }
    const SURFACE: u32 = 56;
    let mut h = wet_scene(FluidSettings::default(), |x, y| match (x, y) {
        (_, FLOOR..) => Some(Material::Rock),
        (38..40 | 120..122, SURFACE..) => Some(Material::Rock),
        (40..120, SURFACE..) => Some(Material::Water),
        _ => None,
    });
    for tick in 0..60 {
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        h.renderer.set_time(tick, 0.0, 60.0);
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        if tick < 10 {
            for i in 0..8 {
                let x = 50.0 + i as f32 * 8.0;
                f.fluid_emit(Vec2::new(x, SURFACE as f32), [1.0, 0.0, 0.0, 0.0], 8.0);
                f.fluid_impulse(Vec2::new(x, SURFACE as f32 - 8.0), Vec2::new(0.0, 1.0), 8.0);
            }
        }
        drop(f);
        h.render();
    }
    std::fs::create_dir_all("target/shots/83f").unwrap();
    h.save_final("target/shots/83f/smoke_on_water.png").unwrap();
    let s = h.renderer.read_fluid().unwrap();
    let world = |i: usize| {
        let (cx, cy) = ((i as u32 % s.size.0) as f32, (i as u32 / s.size.0) as f32);
        ((cx + 0.5) * s.scale as f32 - GUARD as f32, (cy + 0.5) * s.scale as f32 - GUARD as f32)
    };
    let in_water = |(x, y): (f32, f32)| (40.0..120.0).contains(&x) && (SURFACE as f32..FLOOR as f32).contains(&y);
    let wet = s.dye.iter().enumerate().filter(|&(i, _)| in_water(world(i))).map(|(_, d)| d[0]).fold(0.0, f32::max);
    let above = s.dye.iter().enumerate().filter(|&(i, _)| !in_water(world(i)) && world(i).1 < SURFACE as f32 && (40.0..120.0).contains(&world(i).0)).map(|(_, d)| d[0]).sum::<f32>();
    println!("densest dye in the water {wet}, dye above it {above:.1}");
    assert!(wet <= 0.05, "no smoke inside the water: {wet}");
    assert!(above > 5.0, "the smoke stays over it: {above}");
}
