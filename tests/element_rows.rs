//! A picture for each element situation that has no actor
//! of its own: each scene is built, run for as long as the situation takes, and saved as
//! `target/shots/33/NN_name.png`. The behaviour itself is tested in the items' own test
//! files; these are for a person to look at.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::particles::ParticleKind;
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::fields::Field;

const DIR: &str = "target/shots/33";

/// The colour a scene draws each built-in material in.
fn colour(m: Material) -> [u8; 4] {
    let [r, g, b] = match m {
        Material::Sand => [220, 190, 110],
        Material::Water => [40, 110, 220],
        Material::Wood => [120, 84, 50],
        Material::Bedrock => [60, 55, 50],
        Material::Smoke => [70, 66, 64],
        Material::Steam => [220, 225, 230],
        Material::Grass => [70, 150, 50],
        Material::Ice => [190, 220, 240],
        Material::Glass => [180, 220, 215],
        Material::Lava => [240, 100, 30],
        Material::Metal => [160, 160, 170],
        Material::Dirt => [110, 80, 55],
        Material::Oil => [70, 52, 28],
        Material::Acid => [140, 230, 60],
        Material::Powder => [58, 56, 62],
        _ => [90, 80, 70],
    };
    [r, g, b, 255]
}

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 8192, max_particles: 4096, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.45, 0.45, 0.5);
    // Sparks and arcs.
    r.particles.set_kind(1, ParticleKind { gravity: -0.01, bounce: 0.0, emissive: 1.0, fade_ticks: 10.0, collide: false, layer: 20, ..Default::default() });
    h
}

/// Builds a scene of 96 by 64 from `ground`, lets `setup` change it, runs it for `ticks`
/// ticks calling `each` before every one, and saves the last frame as `name`.
fn scene(name: &str, ground: impl Fn(u32, u32) -> Option<Material>, setup: impl FnOnce(&mut Terrain), ticks: u64, mut each: impl FnMut(&mut Terrain, u64)) {
    let mut h = renderer();
    let t = h.world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.fire.sparks = 0.02;
    t.fire.spark_kind = 1;
    (t.current.arcs, t.current.arc_kind) = (0.3, 1);
    t.generate_materials(|x, y| ground(x, y).map(|m| (colour(m), m)));
    setup(t);
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([150, 165, 185]));
    std::fs::create_dir_all(DIR).unwrap();
    for tick in 0..ticks {
        each(h.world.terrain.as_mut().unwrap(), tick);
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        // Short scenes are drawn every tick, long ones for their last few, so that sparks
        // and arcs are in the air.
        if ticks <= 60 || tick + 6 >= ticks {
            h.renderer.sim_steps = 1;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            h.render();
        }
    }
    h.save_final(format!("{DIR}/{name}.png")).unwrap();
}

fn floor(y: u32) -> bool {
    y >= 56
}

#[test]
fn fire_rows() {
    // 1. A flame touches dry grass: it races across the field.
    let field = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Dirt),
        (4..92, 54..56) => Some(Material::Grass),
        _ => None,
    };
    scene("01_flame_on_dry_grass", field, |t| { t.ignite_circle(Vec2::new(5.0, 55.0), 2.0); }, 25, |_, _| {});
    // 2. The same flame on a wooden wall: it catches slowly and burns long.
    let wall = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (40..48, 20..56) => Some(Material::Wood),
        _ => None,
    };
    scene("02_flame_on_a_wooden_wall", wall, |t| { t.ignite_circle(Vec2::new(40.5, 50.0), 2.0); }, 120, |_, _| {});
    // 3. Fire on a windy day: wind is a weather item, not built yet; fire in still air.
    scene("03_fire_on_a_windy_day_no_wind_yet", field, |t| { t.ignite_circle(Vec2::new(48.0, 55.0), 2.0); }, 12, |_, _| {});
    // 4. Fire under a shelf: it climbs faster than it spreads down.
    let post = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (20..76, 10..13) => Some(Material::Rock),
        (44..50, 13..56) => Some(Material::Wood),
        _ => None,
    };
    scene("04_fire_under_a_shelf", post, |t| { t.ignite_circle(Vec2::new(47.0, 36.0), 2.5); }, 45, |_, _| {});
    // 5. Wet grass meets fire: the wet strip (right) steams first and catches later.
    scene(
        "05_wet_grass_meets_fire",
        |x, y| match (x, y) {
            _ if floor(y) => Some(Material::Dirt),
            (4..46 | 50..92, 54..56) => Some(Material::Grass),
            _ => None,
        },
        |t| {
            for x in 50..92 {
                for y in 54..56 {
                    t.fields.set(Field::Moisture, x, y, 200);
                }
            }
            t.ignite_circle(Vec2::new(5.0, 55.0), 2.0);
            t.ignite_circle(Vec2::new(51.0, 55.0), 2.0);
        },
        20,
        |_, _| {},
    );
    // 6. Fire in an open hut: smoke gathers under the roof and spills out of the door.
    let hut = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (20..76, 20..23) | (20..23, 23..56) => Some(Material::Rock),
        (73..76, 23..40) => Some(Material::Rock),
        (30..50, 50..56) => Some(Material::Wood),
        _ => None,
    };
    scene(
        "06_fire_in_an_open_hut",
        hut,
        |t| {
            t.fire.smoke = 0.05;
            t.ignite_circle(Vec2::new(31.0, 52.0), 2.5);
        },
        220,
        |_, _| {},
    );
    // 7. Fire in a sealed room: smoke fills it and the fire goes out with wood left.
    // The chamber of tests/gases.rs: 30 by 20 inside, packed with wood but for a gap of
    // air over it.
    let sealed = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (33 | 64, 20..=41) | (33..=64, 20 | 41) => Some(Material::Rock),
        (34..64, 30..41) => Some(Material::Wood),
        _ => None,
    };
    scene(
        "07_fire_in_a_sealed_room",
        sealed,
        |t| {
            (t.fire.smoke, t.fire.needs_air) = (0.3, true);
            t.ignite_circle(Vec2::new(48.0, 30.0), 2.0);
        },
        3000,
        |_, _| {},
    );
    // 8. Water on fire: it goes out with steam, and the water is used up.
    let plank = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (20..76, 50..56) => Some(Material::Wood),
        _ => None,
    };
    scene("08_water_on_fire", plank, |t| { t.ignite_circle(Vec2::new(21.0, 52.0), 3.0); }, 140, |t, tick| {
        if tick == 120 {
            t.paint_material(Vec2::new(40.0, 40.0), 5.0, colour(Material::Water), Material::Water);
        }
    });
}

#[test]
fn heat_rows() {
    // 9. Steam under a cold ceiling: it condenses and drips back down.
    let room = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (10..86, 8..11) => Some(Material::Rock),
        (30..66, 11..26) => Some(Material::Steam),
        _ => None,
    };
    scene("09_steam_under_a_cold_ceiling", room, |_| {}, 110, |_, _| {});
    // 10. Lava meets water: the water boils off and the lava crusts where they touch.
    let meet = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (0..4 | 92.., _) => Some(Material::Rock),
        (4..48, 40..56) => Some(Material::Lava),
        (48..92, 40..56) => Some(Material::Water),
        _ => None,
    };
    scene("10_lava_meets_water", meet, |_| {}, 120, |_, _| {});
    // 11. Wood beside lava, not touching: a beam a pixel above the lava catches across
    // the gap.
    let gap = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (10..86, 44..56) => Some(Material::Lava),
        (0..10 | 86.., 36..56) => Some(Material::Rock),
        // Row 43 is the gap of air between the beam and the lava.
        (30..66, 38..=42) => Some(Material::Wood),
        _ => None,
    };
    scene("11_wood_beside_lava_not_touching", gap, |_| {}, 240, |_, _| {});
    // 12. Ice near heat: it melts to water.
    let shelf = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (10..40, 46..56) => Some(Material::Lava),
        (9, 40..56) | (40, 40..56) => Some(Material::Rock),
        (41..80, 40..46) => Some(Material::Ice),
        (41..80, 46..56) => Some(Material::Rock),
        _ => None,
    };
    scene("12_ice_near_heat", shelf, |_| {}, 400, |_, _| {});
    // 13. Water in the cold: it freezes from the surface down.
    let pond = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (0..10 | 86.., 30..) => Some(Material::Rock),
        (10..86, 30..56) => Some(Material::Water),
        _ => None,
    };
    scene("13_water_in_the_cold", pond, |t| t.set_ambient_heat(2), 900, |_, _| {});
    // 14. A metal bar heated at one end glows along it; a rock bar below does not.
    let bars = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (10..86, 24..27) => Some(Material::Metal),
        (10..86, 40..43) => Some(Material::Rock),
        _ => None,
    };
    scene("14_metal_bar_heated_at_one_end", bars, |_| {}, 400, |t, _| {
        for y in (24..27).chain(40..43) {
            for x in 10..13 {
                t.fields.set(Field::Heat, x, y, 250);
            }
        }
    });
    // 15. Sand in great heat fuses into glass.
    let dune = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (10..86, 36..56) => Some(Material::Sand),
        _ => None,
    };
    scene("15_sand_in_great_heat", dune, |t| {
        for y in 44..56 {
            for x in 30..66 {
                t.fields.set(Field::Heat, x, y, 230);
            }
        }
        t.wake_materials();
    }, 10, |_, _| {});
}

#[test]
fn water_and_growth_rows() {
    // 16. Water poured on dirt soaks in and turns it to mud that slumps.
    let bed = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (8..88, 36..56) => Some(Material::Dirt),
        _ => None,
    };
    scene("16_water_poured_on_dirt", bed, |_| {}, 150, |t, tick| {
        if tick < 120 {
            t.paint_material(Vec2::new(48.0, 30.0), 2.5, colour(Material::Water), Material::Water);
        }
    });
    // 17. Rain on a field: the wet half (right; rain is a weather item, so it is set by
    // hand) burns slower than the dry half.
    let field = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Dirt),
        (4..92, 54..56) => Some(Material::Grass),
        _ => None,
    };
    scene("17_rain_on_a_field", field, |t| {
        for x in 48..92 {
            for y in 54..58 {
                t.fields.set(Field::Moisture, x, y, 120);
            }
        }
        t.ignite_circle(Vec2::new(47.0, 55.0), 2.0);
    }, 30, |_, _| {});
    // 23. Damp dirt open to the sky grows grass, and it grows back on burnt ground.
    let meadow = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (8..88, 44..56) => Some(Material::Dirt),
        (48, 43) => Some(Material::Grass),
        _ => None,
    };
    scene("23_damp_dirt_grows_grass", meadow, |_| {}, 2000, |t, _| {
        for y in 43..56 {
            for x in 8..88 {
                if t.material_at(x, y) == Some(Material::Dirt) || t.material_at(x, y) == Some(Material::Grass) {
                    t.fields.set(Field::Moisture, x, y, 80);
                }
            }
        }
    });
}

/// Two pools in a rock floor, side by side, a pillar of rock between them.
fn pools(x: u32, y: u32) -> Option<Material> {
    match (x, y) {
        (6..44 | 52..90, 36..56) => Some(Material::Water),
        (6..44 | 52..90, 30..36) => None,
        (_, 30..) => Some(Material::Rock),
        _ => None,
    }
}

#[test]
fn current_rows() {
    // 18 and 19. Current into a pool: all of it live, arcs on its surface; the second
    // pool, beside it but not touching, stays dead.
    for name in ["18_current_into_a_pool", "19_a_second_pool_stays_dead"] {
        scene(name, pools, |_| {}, 40, |t, tick| {
            if tick % 8 == 4 {
                t.discharge(Vec2::new(20.5, 46.5), 255);
            }
        });
    }
    // 20. A metal fence dipped in the pool carries the current to its far end.
    let fence = |x: u32, y: u32| match (x, y) {
        (40, 24..44) | (40..86, 24) => Some(Material::Metal),
        (6..44, 36..56) => Some(Material::Water),
        (6..44, 30..36) => None,
        (_, 30..) => Some(Material::Rock),
        _ => None,
    };
    scene("20_a_metal_fence_dipped_in_the_pool", fence, |_| {}, 40, |t, tick| {
        if tick % 8 == 0 {
            t.discharge(Vec2::new(14.5, 46.5), 255);
        }
    });
    // 21. Current through wet wood heats it, dries it and sets it alight.
    let plank = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (30..66, 50..56) => Some(Material::Wood),
        _ => None,
    };
    scene("21_current_through_wet_wood", plank, |t| {
        for x in 30..66 {
            for y in 50..56 {
                t.fields.set(Field::Moisture, x, y, 255);
            }
        }
    }, 80, |t, tick| {
        if tick % 5 == 4 && tick <= 60 && t.material_at(48, 50) == Some(Material::Wood) {
            t.discharge(Vec2::new(48.5, 50.5), 255);
        }
    });
    // 22. Lightning on sand leaves a streak of glass (lightning is a weather item: here,
    // strong discharges down a line).
    let dune = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (10..86, 30..56) => Some(Material::Sand),
        _ => None,
    };
    scene("22_lightning_hits_sand", dune, |t| {
        for (i, y) in (30..48).enumerate() {
            t.discharge(Vec2::new(48.5 + (i as f32 * 0.7).sin() * 2.0, y as f32 + 0.5), 255);
        }
        t.wake_materials();
    }, 6, |_, _| {});
}

#[test]
fn oil_acid_and_blast_rows() {
    // 24. Oil on water: it floats, and lit it burns on the surface.
    let oily = |x: u32, y: u32| match (x, y) {
        (0..4 | 92.., _) | (_, 56..) => Some(Material::Rock),
        (4..92, 38..40) => Some(Material::Oil),
        (4..92, 40..56) => Some(Material::Water),
        _ => None,
    };
    scene("24_oil_on_water", oily, |t| { t.ignite_circle(Vec2::new(48.0, 38.5), 3.0); }, 40, |_, _| {});
    // 25. Acid on rock eats through and gives off gas; a glass cup holds it.
    let pit = |x: u32, y: u32| match (x, y) {
        (60..80, 30..50) if (62..78).contains(&x) && y < 48 => Some(Material::Acid),
        (60..80, 30..50) => Some(Material::Glass),
        (10..40, 26..36) => Some(Material::Acid),
        (_, 26..) => Some(Material::Rock),
        _ => None,
    };
    scene("25_acid_on_rock", pit, |_| {}, 400, |_, _| {});
    // 26. A trail of powder lit at one end: a chain of small blasts.
    let trail = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (6..90, 54..56) => Some(Material::Powder),
        _ => None,
    };
    scene("26_a_trail_of_powder", trail, |t| { t.ignite_circle(Vec2::new(7.0, 55.0), 1.5); }, 9, |_, _| {});
    // 27. A blast in a sand bank beside a pool: sand and water thrown, landing again.
    let bank = |x: u32, y: u32| match (x, y) {
        _ if floor(y) => Some(Material::Rock),
        (0..30, 30..56) => Some(Material::Sand),
        (30..60, 44..56) => Some(Material::Water),
        (60..64, 40..56) => Some(Material::Rock),
        _ => None,
    };
    scene("27_a_blast_in_a_sand_bank", bank, |t| { t.explode(Vec2::new(28.0, 40.0), 7.0, 0, |_| {}); }, 8, |_, _| {});
}
