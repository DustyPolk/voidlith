//! Pure-CPU tests for `WeatherSim` directly against `World` without booting `Headless` or a GPU
//! (SPEC.md section 15.5).

use voidlith::prelude::*;
use voidlith::sim::bubbles::Bubbles;
use voidlith::sim::weather::{Climate, MAX_PROBES, Readings, WeatherEvent, WeatherSim, WeatherState};
use voidlith::world::fields::Field;

const ROCK: [u8; 4] = [100, 92, 84, 255];

fn rock_world(w: u32, h: u32, origin: Vec2, f: impl FnMut(u32, u32) -> Option<([u8; 4], Material)>) -> World {
    let mut world = World::new();
    world.create_terrain(w, h, origin, 10).generate_materials(f);
    world
}

#[test]
fn rain_probes_hit_open_ground_and_water_never_under_roof_and_steam_hot_rock() {
    // A floor at row 80 and a roof from x 60..110, rows 50..56 with walls down to the floor.
    let mut world = rock_world(160, 90, Vec2::ZERO, |x, y| match (x, y) {
        (_, 80..) => Some((ROCK, Material::Rock)),
        (60..110, 50..56) => Some(([150, 110, 70, 255], Material::Rock)),
        (60..64 | 106..110, 56..80) => Some(([150, 110, 70, 255], Material::Rock)),
        _ => None,
    });
    let mut weather = WeatherSim::new(1);
    let r = Readings { cover: 1.0, rain: 1.0, wetness: 0.5, ..Default::default() };
    let mut hits = 0;
    for tick in 0..300 {
        weather.rain_probes(&mut world, &r, Vec2::new(80.0, 45.0), 160.0, tick);
        assert!(weather.rain_hits().len() <= MAX_PROBES);
        for hit in weather.rain_hits() {
            let p = hit.pos;
            assert!(
                !(p.x >= 64.0 && p.x < 106.0 && p.y >= 56.0 && p.y < 81.0),
                "tick {tick}: probe hit under the roof at {p}"
            );
            let sky = world.sky_y(p.x);
            assert!(p.y >= sky && p.y < sky + 2.0, "tick {tick}: {p} not on sky line {sky}");
            hits += 1;
        }
    }
    assert!(hits > 2000, "{hits} hits");
    // No rain -> no hits.
    weather.rain_probes(&mut world, &Readings::default(), Vec2::new(80.0, 45.0), 160.0, 300);
    assert!(weather.rain_hits().is_empty());

    // Water surface detection on a pool.
    let mut pool = rock_world(160, 40, Vec2::new(-80.0, 0.0), |_, y| match y {
        36.. => Some((ROCK, Material::Rock)),
        28..36 => Some(([40, 110, 220, 255], Material::Water)),
        _ => None,
    });
    weather.rain_probes(&mut pool, &Readings { rain: 1.0, ..Default::default() }, Vec2::ZERO, 32.0, 1);
    assert_eq!(weather.rain_hits().len(), MAX_PROBES);
    assert!(weather.rain_hits().iter().all(|h| h.water && h.pos.y >= 28.0 && h.pos.y < 30.0));

    // Hot terrain steams when probes hit; plain rock does not.
    let mut hot = rock_world(160, 90, Vec2::ZERO, |_, y| (y >= 80).then_some((ROCK, Material::Rock)));
    let mut steam_events = 0u32;
    for n in 0..30 {
        let t = hot.terrain.as_mut().unwrap();
        for x in (0..160).step_by(4) {
            t.heat_circle(Vec2::new(x as f32 + 0.5, 81.0), 3.0, 120);
        }
        weather.rain_probes(&mut hot, &r, Vec2::new(80.0, 45.0), 160.0, n);
        steam_events += weather.steam_spawned();
        hot.simulate_materials(n, 0.0, &Bubbles::default());
    }
    let t = hot.terrain.as_ref().unwrap();
    let steam_cells = (0..90).flat_map(|y| (0..160).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Steam)).count();
    assert!(steam_cells > 20 && steam_events > 20, "steam_cells={steam_cells}, steam_events={steam_events}");
}

#[test]
fn rainfall_accumulates_water_to_budget_soaks_grass_puts_out_fire_and_evaporates() {
    let mut world = rock_world(160, 90, Vec2::ZERO, |x, y| {
        (y >= 80 || (y >= 30 && !(8..152).contains(&x))).then_some((ROCK, Material::Rock))
    });
    let mut weather = WeatherSim::new(1);
    weather.rainfall.max_rain_cells = 300;
    let downpour = Readings { cover: 1.0, rain: 1.0, wetness: 1.0, ..Default::default() };
    let clear = Readings::default();
    let focus = Vec2::new(80.0, 45.0);
    for tick in 0..900 {
        weather.rain_probes(&mut world, &downpour, focus, 160.0, tick);
        weather.rain_on_world(&mut world, &downpour, focus, 160.0, tick);
        world.simulate_materials(tick, 0.0, &Bubbles::default());
    }
    let count_mat = |w: &World, m: Material| {
        let t = w.terrain.as_ref().unwrap();
        (0..90).flat_map(|y| (0..160).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(m)).count()
    };
    assert_eq!(weather.rain_water(), 300);
    assert_eq!(count_mat(&world, Material::Water), 300);

    // Clear weather evaporates the added water and drops rain_water in lockstep.
    for tick in 900..2100 {
        weather.rain_probes(&mut world, &clear, focus, 160.0, tick);
        weather.rain_on_world(&mut world, &clear, focus, 160.0, tick);
        world.simulate_materials(tick, 0.0, &Bubbles::default());
    }
    assert!(count_mat(&world, Material::Water) < 5);
    assert_eq!(count_mat(&world, Material::Water), weather.rain_water() as usize);

    // Rain puts out exposed fire and soaks grass moisture.
    let mut meadow = rock_world(160, 90, Vec2::ZERO, |x, y| {
        if (78..80).contains(&y) && (10..150).contains(&x) {
            Some(([70, 150, 50, 255], Material::Grass))
        } else {
            (y >= 80).then_some((ROCK, Material::Rock))
        }
    });
    meadow.terrain.as_mut().unwrap().ignite_circle(Vec2::new(80.0, 79.0), 4.0);
    let mut w2 = WeatherSim::new(2);
    for tick in 0..300 {
        w2.rain_probes(&mut meadow, &downpour, focus, 160.0, tick);
        w2.rain_on_world(&mut meadow, &downpour, focus, 160.0, tick);
        meadow.simulate_materials(tick, 0.0, &Bubbles::default());
    }
    assert_eq!(count_mat(&meadow, Material::Fire), 0, "exposed fire put out by rain");
    let t = meadow.terrain.as_ref().unwrap();
    let soaked = (10..150).filter(|&x| t.fields.get(Field::Moisture, x, 78) > 0).count();
    assert!(soaked > 40, "grass soaked by rain: {soaked}");
}

#[test]
fn snow_piles_on_open_ground_melts_in_rain_and_drifts_into_wall_lee() {
    let focus = Vec2::new(80.0, 45.0);
    let count_snow = |w: &World, xs: std::ops::Range<i32>| {
        let t = w.terrain.as_ref().unwrap();
        xs.flat_map(|x| (0..80).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Snow)).count()
    };

    // 1. Snow piles on open ground and never under a roof.
    let mut world = rock_world(160, 90, Vec2::ZERO, |x, y| {
        let roof = (96..156).contains(&x) && (46..50).contains(&y);
        let post = (96..99).contains(&x) && y >= 46;
        (y >= 80 || roof || post).then_some((ROCK, Material::Rock))
    });
    world.terrain.as_mut().unwrap().set_ambient_heat(3);
    let mut weather = WeatherSim::new(1);
    let snowfall = Readings { cover: 1.0, rain: 0.6, cold: 0.75, ..Default::default() };
    for tick in 0..1800 {
        weather.rain_probes(&mut world, &snowfall, focus, 160.0, tick);
        weather.rain_on_world(&mut world, &snowfall, focus, 160.0, tick);
        world.simulate_materials(tick, 0.0, &Bubbles::default());
    }
    let open_snow = count_snow(&world, 0..96);
    let under_roof = {
        let t = world.terrain.as_ref().unwrap();
        (100..148).flat_map(|x| (50..80).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Snow)).count()
    };
    assert!(open_snow > 100, "snow piled on open ground: {open_snow}");
    assert_eq!(under_roof, 0, "no snow under the roof");
    assert_eq!(weather.rain_water() as usize, count_snow(&world, 0..160));

    // 2. Warm rain melts snow into water.
    let before = count_snow(&world, 0..160);
    let warm_rain = Readings { cover: 1.0, rain: 1.0, cold: 0.2, ..Default::default() };
    for tick in 1800..2400 {
        weather.rain_probes(&mut world, &warm_rain, focus, 160.0, tick);
        weather.rain_on_world(&mut world, &warm_rain, focus, 160.0, tick);
        world.simulate_materials(tick, 0.0, &Bubbles::default());
    }
    assert!(count_snow(&world, 0..160) < before / 2, "rain melted snow: {before} -> {}", count_snow(&world, 0..160));

    // 3. Wind drifts snow into the lee of a wall while conserving total snow pixels.
    let mut walled = rock_world(160, 90, Vec2::ZERO, |x, y| {
        if y >= 80 || ((78..81).contains(&x) && y >= 73) {
            Some((ROCK, Material::Rock))
        } else if y >= 77 {
            Some(([236, 242, 250, 255], Material::Snow))
        } else {
            None
        }
    });
    walled.terrain.as_mut().unwrap().set_ambient_heat(3);
    let total = count_snow(&walled, 0..160);
    let lee0 = count_snow(&walled, 81..89);
    let gale = Readings { cover: 0.3, wind: Vec2::new(1.5, 0.0), cold: 0.75, ..Default::default() };
    let mut w3 = WeatherSim::new(3);
    for tick in 0..3600 {
        w3.rain_probes(&mut walled, &gale, focus, 160.0, tick);
        w3.rain_on_world(&mut walled, &gale, focus, 160.0, tick);
        walled.simulate_materials(tick, gale.wind.x, &Bubbles::default());
    }
    let lee1 = count_snow(&walled, 81..89);
    assert!(lee1 > lee0, "snow drifted into the lee: {lee0} -> {lee1}");
    assert_eq!(count_snow(&walled, 0..160), total, "drifting conserves total snow");
}

#[test]
fn ground_strikes_seek_highest_open_ground_and_affect_materials() {
    let mut world = rock_world(640, 200, Vec2::ZERO, |x, y| {
        let ground = 160 + ((x as f32 * 0.05).sin() * 8.0) as u32;
        match (x, y) {
            (300..304, 60..) => Some((ROCK, Material::Rock)), // tower
            (100..160, 100..106) => Some(([120, 84, 50, 255], Material::Rock)), // roof
            (110..114 | 146..150, 106..) if y < ground => Some(([120, 84, 50, 255], Material::Rock)),
            _ => (y >= ground).then_some((ROCK, Material::Rock)),
        }
    });
    let weather = WeatherSim::new(1);
    // Within reach of tower -> hits top of tower.
    assert_eq!(weather.ground_strike(&mut world, Vec2::new(272.0, 0.0)), Some(Vec2::new(300.5, 60.0)));
    // Out of reach -> lands on hills.
    let far = weather.ground_strike(&mut world, Vec2::new(240.0, 0.0)).unwrap();
    assert!(far.y > 140.0, "{far}");
    // Empty sky -> None (sky flash).
    assert_eq!(weather.ground_strike(&mut world, Vec2::new(-200.0, 0.0)), None);
    // Never under roof.
    let roof_hit = weather.ground_strike(&mut world, Vec2::new(130.0, 0.0)).unwrap();
    assert!(roof_hit.y <= 100.0, "struck roof top, never under it: {roof_hit}");

    // Water becomes live, wood catches fire, sand fuses into glass.
    let strike_on = |m: Material, rgba: [u8; 4], ticks: u64| {
        let mut w = rock_world(96, 64, Vec2::ZERO, |x, y| match (x, y) {
            (_, 56..) => Some((ROCK, Material::Rock)),
            (40..56, 48..56) => Some((rgba, m)),
            _ => None,
        });
        let hit = weather.ground_strike(&mut w, Vec2::new(48.0, 0.0)).expect("lands");
        for tick in 0..ticks {
            w.simulate_materials(tick, 0.0, &Bubbles::default());
        }
        (w, hit)
    };
    let (water_w, hit) = strike_on(Material::Water, [40, 110, 220, 255], 0);
    assert_eq!(hit, Vec2::new(48.5, 48.0));
    assert!(water_w.terrain.as_ref().unwrap().charge_at(48, 48) > 0);

    let (wood_w, _) = strike_on(Material::Wood, [120, 84, 50, 255], 4);
    let t = wood_w.terrain.as_ref().unwrap();
    let burning = (0..96).flat_map(|x| (0..64).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Fire)).count();
    assert!(burning > 0, "wood caught fire");

    let (sand_w, hit) = strike_on(Material::Sand, [220, 190, 110, 255], 4);
    assert_eq!(sand_w.terrain.as_ref().unwrap().material_at(hit.x as i32, hit.y as i32), Some(Material::Glass));
}

#[test]
fn before_and_after_update_drive_full_deterministic_weather_tick() {
    let mut world = rock_world(160, 90, Vec2::ZERO, |_, y| (y >= 80).then_some((ROCK, Material::Rock)));
    let mut weather = WeatherSim::new(7);
    weather.set_climate(Climate::wintry());
    weather.force(WeatherState::Rain, 1);
    weather.hold(true);
    weather.set_focus(Vec2::new(80.0, 45.0));

    // before_update steps the clock, syncs wintry ambient heat, runs probes/snow, and returns wind/gust.
    let mut active_wind = None;
    for tick in 0..60 {
        active_wind = weather.before_update(&mut world, tick, 60, 160.0);
        if tick == 10 {
            weather.strike(Vec2::new(80.0, 0.0));
        }
        weather.after_update(&mut world);
        if tick == 10 {
            assert!(
                weather.events().iter().any(|e| matches!(e, WeatherEvent::Lightning { pos, ground: true } if pos.y <= 80.0 && pos.y >= 75.0 && (pos.x - 80.0).abs() <= 48.5)),
                "after_update landed game-triggered strike on floor/snow: {:?}",
                weather.events()
            );
        }
        world.simulate_materials(tick, active_wind.map_or(0.0, |(w, _)| w.x), &Bubbles::default());
    }
    assert!(active_wind.is_some());
    assert!(world.terrain.as_ref().unwrap().fields.ambient_heat() < 7, "wintry climate cooled terrain ambient heat");

    // Turning weather off restores terrain's previous ambient heat and returns None.
    weather.off();
    assert_eq!(weather.before_update(&mut world, 60, 60, 160.0), None);
    assert_eq!(world.terrain.as_ref().unwrap().fields.ambient_heat(), 7);
}
