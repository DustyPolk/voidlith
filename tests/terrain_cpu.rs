//! Pure-CPU tests for `Terrain` without booting `Headless` or a GPU device.

use voidlith::prelude::*;
use voidlith::sim::StateHash;
use voidlith::world::events::MaterialEvent;
use voidlith::world::fields::Field;

#[test]
fn terrain_constructs_carves_paints_and_raycasts_without_gpu() {
    let mut t = Terrain::new(64, 36, Vec2::new(10.0, 20.0), 10);
    assert_eq!(t.size(), (64, 36));
    assert!(!t.solid(Vec2::new(20.0, 45.0)));

    // Fill the bottom half with rock.
    t.generate(|_, y| (y >= 18).then_some([140, 120, 100, 255]));
    assert!(!t.solid_at(20, 10));
    assert!(t.solid_at(20, 25));
    assert!(t.solid(Vec2::new(30.5, 45.5)));
    assert_eq!(t.material_at(20, 25), Some(Material::Rock));
    assert_eq!(t.pixel(20, 25), Some([140, 120, 100, 255]));

    // Raycast from sky straight down into rock hits the top surface (y = 20 + 18 = 38).
    let hit = t.raycast(Vec2::new(30.5, 22.5), Vec2::new(30.5, 55.5)).expect("ray hits rock");
    assert!((hit.y - 38.0).abs() <= 1.0, "expected hit near y=38, got {hit:?}");

    // Carve a hole at world (30.5, 45.5) (local 20.5, 25.5).
    let mut removed = 0usize;
    t.carve_circle(Vec2::new(30.5, 45.5), 4.0, |_| removed += 1);
    assert!(removed > 30, "expected carved pixels, got {removed}");
    assert!(!t.solid(Vec2::new(30.5, 45.5)));
    assert!(!t.overlaps(Vec2::new(29.0, 44.0), Vec2::new(32.0, 47.0)));

    // Paint rock back into the hole.
    t.paint_circle(Vec2::new(30.5, 45.5), 4.0, [80, 90, 100, 255]);
    assert!(t.solid(Vec2::new(30.5, 45.5)));
    assert!(t.overlaps(Vec2::new(29.0, 44.0), Vec2::new(32.0, 47.0)));
    assert_eq!(t.pixel(20, 25), Some([80, 90, 100, 255]));

    // Scorch darkens the painted rock while keeping it solid.
    t.scorch_circle(Vec2::new(30.5, 45.5), 4.0, 0.5);
    let scorched = t.pixel(20, 25).unwrap();
    assert_eq!(scorched[3], 255);
    assert!(scorched[0] < 80 && scorched[1] < 90 && scorched[2] < 100, "expected darker pixel, got {scorched:?}");
}

#[test]
fn terrain_stages_back_wall_on_cpu_without_gpu() {
    let mut t = Terrain::new(32, 24, Vec2::ZERO, 10);

    // Before generate_back, in-bounds back pixels are transparent and out-of-bounds are None.
    assert_eq!(t.back_pixel(4, 4), Some([0, 0, 0, 0]));
    assert_eq!(t.back_pixel(-1, 0), None);
    assert_eq!(t.back_pixel(32, 0), None);

    // Stage a back wall on the lower half without needing any GPU handle.
    t.generate_back(|x, y| (y >= 12).then_some([x as u8 * 4, y as u8 * 5, 180]));
    assert_eq!(t.back_pixel(5, 4), Some([0, 0, 0, 0]));
    assert_eq!(t.back_pixel(5, 15), Some([20, 75, 180, 255]));
    // Back wall never blocks movement or rays.
    assert!(!t.solid_at(5, 15));
    assert_eq!(t.raycast(Vec2::new(5.5, 0.5), Vec2::new(5.5, 23.5)), None);

    // Regenerating the back wall overwrites and clears previously filled cells.
    t.generate_back(|_, y| (y < 8).then_some([90, 80, 70]));
    assert_eq!(t.back_pixel(5, 4), Some([90, 80, 70, 255]));
    assert_eq!(t.back_pixel(5, 15), Some([0, 0, 0, 0]));
}

#[test]
fn terrain_simulates_materials_and_reactions_without_gpu() {
    let setup = || {
        let mut t = Terrain::new(48, 36, Vec2::ZERO, 10);
        t.generate_materials(|x, y| match (x, y) {
            // Basin floor and walls of rock.
            (_, 32..) | (0..=2, _) | (45..=47, _) => Some(([90, 80, 70, 255], Material::Rock)),
            // Suspended sand column on the left.
            (8..=14, 4..=10) => Some(([220, 190, 110, 255], Material::Sand)),
            // Water drop in the middle.
            (20..=26, 6..=12) => Some(([40, 110, 220, 255], Material::Water)),
            // Wood block on the right.
            (34..=42, 26..=31) => Some(([120, 84, 50, 255], Material::Wood)),
            _ => None,
        });
        t
    };

    let mut a = setup();
    let mut b = setup();
    let lit = a.ignite_circle(Vec2::new(38.0, 27.0), 2.5);
    assert!(lit > 0, "expected wood pixels to ignite");
    assert_eq!(b.ignite_circle(Vec2::new(38.0, 27.0), 2.5), lit);

    for tick in 0..80 {
        a.simulate(tick);
        b.simulate(tick);
    }

    // Sand has fallen from its original height and rests near the floor.
    assert_eq!(a.material_at(11, 5), None, "sand fell out of its starting position");
    assert_eq!(a.material_at(11, 31), Some(Material::Sand), "sand settled onto the rock floor");

    // Water has pooled on the floor and is liquid, not solid.
    let water_pos = (3..45).find(|&x| a.liquid_at(x, 31)).expect("water pooled on the floor");
    assert!(!a.solid_at(water_pos, 31));
    assert!(a.liquid(Vec2::new(water_pos as f32 + 0.5, 31.5)));

    // Two independent pure-CPU runs produce identical deterministic hashes.
    let (mut ha, mut hb) = (StateHash::new(), StateHash::new());
    a.hash_into(&mut ha);
    b.hash_into(&mut hb);
    assert_eq!(ha.finish(), hb.finish());
}

#[test]
fn terrain_edit_log_undoes_carve_paint_and_simulation_without_gpu() {
    let mut t = Terrain::new(48, 36, Vec2::ZERO, 10);
    t.keep_edits(1 << 14);
    t.generate_materials(|x, y| match (x, y) {
        (_, 28..) => Some(([100, 90, 80, 255], Material::Rock)),
        (16..=24, 6..=12) => Some(([220, 190, 110, 255], Material::Sand)),
        _ => None,
    });

    let mut before = StateHash::new();
    t.hash_into(&mut before);
    let mark = t.edit_mark();

    // Mutate via carve, paint, and falling-sand simulation.
    t.carve_circle(Vec2::new(10.5, 31.5), 3.0, |_| {});
    t.paint_circle(Vec2::new(36.5, 16.5), 3.0, [50, 60, 70, 255]);
    for tick in 0..25 {
        t.simulate(tick);
    }

    assert!(!t.solid_at(10, 31));
    assert!(t.solid_at(36, 16));
    assert_eq!(t.material_at(20, 6), None);
    assert!(t.can_undo_edits(mark));

    assert!(t.undo_edits(mark));
    assert!(t.solid_at(10, 31));
    assert!(!t.solid_at(36, 16));
    assert_eq!(t.material_at(20, 6), Some(Material::Sand));

    let mut after = StateHash::new();
    t.hash_into(&mut after);
    assert_eq!(before.finish(), after.finish(), "undo restores exact terrain state hash");

    // Regenerating forgets old marks.
    t.generate(|_, _| None);
    assert!(!t.can_undo_edits(mark));
}

#[test]
fn terrain_growth_and_phase_changes_uphold_edit_log_and_wake_invariants_without_gpu() {
    let mut t = Terrain::new(48, 32, Vec2::ZERO, 10);
    t.keep_edits(1 << 15);
    t.generate_materials(|_, y| (y >= 20).then_some(([110, 80, 55, 255], Material::Dirt)));

    // Settle initial regions so everything is asleep, then keep surface dirt damp so grass
    // grows without waking the cellular step.
    t.simulate(0);
    assert_eq!(t.awake_regions(), 0, "static dirt settles immediately");

    let mark = t.edit_mark();
    let mut grew_any = false;
    for tick in 1..=600 {
        for x in 0..48 {
            t.fields.set(Field::Moisture, x, 20, 80);
        }
        t.simulate(tick);
        if (0..48).any(|x| t.material_at(x, 20) == Some(Material::Grass)) {
            grew_any = true;
            break;
        }
    }
    assert!(grew_any, "damp dirt open to air grows grass without GPU");
    assert_eq!(t.awake_regions(), 0, "growth writes pixels without waking asleep regions");

    // Undoing back to `mark` restores every sprouted grass pixel back to dirt.
    assert!(t.undo_edits(mark));
    for x in 0..48 {
        assert_eq!(t.material_at(x, 20), Some(Material::Dirt), "column {x} restored to dirt");
    }

    // Heating water above boiling turns it to steam, and undo restores the original water.
    t.generate_materials(|x, y| match (x, y) {
        (_, 26..) | (0..=2, _) | (45..=47, _) => Some(([60, 55, 50, 255], Material::Bedrock)),
        (18..=28, 22..=25) => Some(([40, 110, 220, 255], Material::Water)),
        _ => None,
    });
    let water_mark = t.edit_mark();
    let mut before_water = StateHash::new();
    t.hash_into(&mut before_water);

    t.heat_circle(Vec2::new(23.5, 23.5), 3.0, 60);
    for tick in 0..30 {
        t.simulate(tick);
    }
    assert!(
        (0..48).any(|x| (0..26).any(|y| t.material_at(x, y) == Some(Material::Steam))),
        "heated water boiled into steam"
    );
    assert!(t.undo_edits(water_mark));
    assert_eq!(t.material_at(23, 23), Some(Material::Water), "undo restores boiled water");
}

#[test]
fn terrain_current_discharge_arcs_and_contact_strikes_without_gpu() {
    let mut t = Terrain::new(64, 40, Vec2::new(4.0, 8.0), 10);
    t.keep_edits(1 << 15);
    t.generate_materials(|x, y| match (x, y) {
        // Bedrock floor and insulated divider wall between two pools.
        (_, 34..) | (30..=32, 20..=33) => Some(([60, 55, 50, 255], Material::Bedrock)),
        // Left pool of water (local x 4..30, y 24..34).
        (4..30, 24..34) => Some(([40, 110, 220, 255], Material::Water)),
        // Right pool of water (isolated by bedrock).
        (33..56, 24..34) => Some(([40, 110, 220, 255], Material::Water)),
        // Wet wood bridge touching the left pool.
        (4..=10, 20..24) => Some(([120, 84, 50, 255], Material::Wood)),
        _ => None,
    });
    for y in 20..24 {
        for x in 4..=10 {
            t.fields.set(Field::Moisture, x, y, 255);
        }
    }
    t.current.arcs = 1.0;

    let left_box = (Vec2::new(4.0 + 14.0, 8.0 + 25.0), Vec2::new(4.0 + 22.0, 8.0 + 32.0));
    let right_box = (Vec2::new(4.0 + 36.0, 8.0 + 25.0), Vec2::new(4.0 + 44.0, 8.0 + 32.0));

    // Before discharge: left pool is liquid, zero charge, zero strike.
    let before = t.contact(left_box.0, left_box.1);
    assert!(before.liquid > 0.9, "box sits in water: {}", before.liquid);
    assert_eq!(before.liquid_material, Some(Material::Water));
    assert_eq!(before.charge, 0);
    assert_eq!(before.struck, 0);

    // Discharge into left pool (world coords offset by origin (4, 8)).
    let reached = t.discharge(Vec2::new(4.0 + 8.5, 8.0 + 28.5), 255);
    assert!(reached >= 26 * 10, "discharge reaches left pool and wet wood: {reached}");
    assert_eq!(t.cut_discharges(), 0);

    // Contact immediately reports both charge and struck in the left pool, and neither in the right pool.
    let hit = t.contact(left_box.0, left_box.1);
    assert!(hit.charge > 100, "left pool is charged: {}", hit.charge);
    assert_eq!(hit.struck, hit.charge, "struck matches highest discharged charge in box");
    let isolated = t.contact(right_box.0, right_box.1);
    assert_eq!(isolated.charge, 0, "bedrock blocks current from reaching right pool");
    assert_eq!(isolated.struck, 0);

    // After simulate: struck is cleared for the next tick while charge remains and arcs emit.
    t.simulate(0);
    let after_tick = t.contact(left_box.0, left_box.1);
    assert_eq!(after_tick.struck, 0, "simulate clears per-tick struck bitmap");
    assert!(after_tick.charge > 0, "charge persists for several ticks");
    assert!(!t.arcs().is_empty() && t.arcs().len() <= 64, "live surface emits arcs: {}", t.arcs().len());

    // Repeated discharges into wet wood heat and ignite it.
    let mut wood_lit = false;
    for tick in 1..60 {
        if tick % 4 == 0 {
            t.discharge(Vec2::new(4.0 + 7.5, 8.0 + 21.5), 255);
        }
        t.simulate(tick);
        if (4..=10).any(|x| (20..24).any(|y| t.material_at(x, y) == Some(Material::Fire))) {
            wood_lit = true;
            break;
        }
    }
    assert!(wood_lit, "wet wood heated by current dries and catches fire");
}

#[test]
fn terrain_explosions_thrown_debris_and_powder_chain_without_gpu() {
    let count_mat = |t: &Terrain, mat: Material| -> usize {
        let (w, h) = t.size();
        (0..h as i32)
            .flat_map(|y| (0..w as i32).map(move |x| (x, y)))
            .filter(|&(x, y)| t.material_at(x, y) == Some(mat))
            .count()
    };

    // Part 1: Sand-bank explosion throws sand, settles deterministically with conservation,
    // and undoes cleanly through EditLog.
    let make_sand = || {
        let mut t = Terrain::new(80, 48, Vec2::ZERO, 10);
        t.keep_edits(1 << 16);
        t.generate_materials(|x, y| match (x, y) {
            (_, 42..) => Some(([60, 55, 50, 255], Material::Bedrock)),
            (8..28, 24..42) => Some(([220, 190, 110, 255], Material::Sand)),
            _ => None,
        });
        t
    };

    let mut a = make_sand();
    let mut b = make_sand();
    let mark = a.edit_mark();
    let sand_before = count_mat(&a, Material::Sand);

    let mut debris_a = 0usize;
    let thrown_a = a.explode(Vec2::new(18.0, 30.0), 5.0, 60, |_| debris_a += 1);
    let thrown_b = b.explode(Vec2::new(18.0, 30.0), 5.0, 60, |_| {});
    assert_eq!(thrown_a, thrown_b);
    assert!(thrown_a > 50, "explosion throws sand pixels: {thrown_a}");
    assert_eq!(debris_a, 0, "sand is thrown rather than reported as static debris");
    assert_eq!(a.flying().len(), thrown_a as usize);

    for tick in 0..1000 {
        a.simulate(tick);
        b.simulate(tick);
        if a.flying().is_empty() && a.awake_regions() == 0 {
            break;
        }
    }
    assert!(a.flying().is_empty(), "all thrown sand landed or left bounds");
    assert_eq!(
        count_mat(&a, Material::Sand) + a.thrown_lost() as usize,
        sand_before,
        "sand is conserved between terrain and lost count"
    );

    let (mut ha, mut hb) = (StateHash::new(), StateHash::new());
    a.hash_into(&mut ha);
    b.hash_into(&mut hb);
    assert_eq!(ha.finish(), hb.finish(), "explosions and thrown debris are deterministic");

    assert!(a.can_undo_edits(mark));
    assert!(a.undo_edits(mark));
    assert_eq!(count_mat(&a, Material::Sand), sand_before);

    // Part 2: Powder trail detonates as a chain of blasts and undoes cleanly.
    let mut p = Terrain::new(80, 48, Vec2::ZERO, 10);
    p.keep_edits(1 << 16);
    p.generate_materials(|x, y| match (x, y) {
        (_, 42..) => Some(([60, 55, 50, 255], Material::Bedrock)),
        (10..70, 40..42) => Some(([58, 56, 62, 255], Material::Powder)),
        _ => None,
    });
    let powder_mark = p.edit_mark();
    assert!(p.ignite_circle(Vec2::new(11.0, 41.0), 1.5) > 0, "powder trail primed");
    let mut total_blasts = 0usize;
    let mut furthest_x = 0.0f32;
    for tick in 0..200 {
        p.simulate(tick);
        for blast in p.blasts() {
            total_blasts += 1;
            furthest_x = furthest_x.max(blast.pos.x);
        }
    }
    assert!(total_blasts >= 5, "powder burned as a chain of blasts: {total_blasts}");
    assert!(furthest_x > 55.0, "powder blast chain propagated along trail: {furthest_x}");
    assert!(p.can_undo_edits(powder_mark));
    assert!(p.undo_edits(powder_mark));
    assert_eq!(count_mat(&p, Material::Powder), 60 * 2);
}

#[test]
fn terrain_combined_sub_simulations_and_undo_without_gpu() {
    let mut t = Terrain::new(96, 48, Vec2::ZERO, 10);
    t.keep_edits(1 << 18);
    t.generate_materials(|x, y| match (x, y) {
        // Bedrock floor and dividers separating regions on one Terrain.
        (_, 44..) | (24, 24..44) | (48, 24..44) | (72, 24..44) => Some(([60, 55, 50, 255], Material::Bedrock)),
        // Bay 1 (x 2..24): acid sitting on rock (cellular reaction).
        (4..20, 36..44) => Some(([90, 80, 70, 255], Material::Rock)),
        (6..18, 30..36) => Some(([90, 220, 60, 255], Material::Acid)),
        // Bay 2 (x 25..48): water pool for current discharge + contact strike.
        (25..48, 34..44) => Some(([40, 110, 220, 255], Material::Water)),
        // Bay 3 (x 49..72): damp dirt shelf for growth.
        (49..72, 34..44) => Some(([110, 80, 55, 255], Material::Dirt)),
        // Bay 4 (x 73..94): sand + powder for explosion/thrown debris.
        (74..86, 30..44) => Some(([220, 190, 110, 255], Material::Sand)),
        (86..94, 42..44) => Some(([58, 56, 62, 255], Material::Powder)),
        _ => None,
    });

    let mark = t.edit_mark();
    let rock_start = (4..20).flat_map(|x| (36..44).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Rock)).count();

    // Keep Bay 3 surface damp so growth can sprout grass.
    for x in 50..71 {
        t.fields.set(Field::Moisture, x, 34, 120);
    }

    // Trigger discharge in Bay 2, explosion + powder ignition in Bay 4.
    let reached = t.discharge(Vec2::new(30.5, 38.5), 240);
    assert!(reached > 100);
    let hit = t.contact(Vec2::new(34.0, 35.0), Vec2::new(42.0, 42.0));
    assert!(hit.struck > 100 && hit.liquid > 0.8);

    let thrown = t.explode(Vec2::new(80.0, 34.0), 4.0, 40, |_| {});
    assert!(thrown > 20);
    assert!(t.ignite_circle(Vec2::new(87.0, 43.0), 1.5) > 0);

    let (mut saw_blasts, mut saw_dissolved, mut saw_grass) = (false, false, false);
    for tick in 0..800 {
        if tick % 20 == 0 {
            for x in 49..72 {
                t.fields.set(Field::Moisture, x, 34, 120);
            }
        }
        t.simulate(tick);
        saw_blasts |= !t.blasts().is_empty();
        saw_dissolved |= t.events().total(MaterialEvent::Dissolved) > 0;
        if !saw_grass {
            saw_grass = (49..72).any(|x| t.material_at(x, 34) == Some(Material::Grass));
        }
        if saw_blasts && saw_dissolved && saw_grass && t.flying().is_empty() {
            break;
        }
    }

    let rock_after = (4..20).flat_map(|x| (36..44).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Rock)).count();
    assert!(rock_after < rock_start && saw_dissolved, "acid dissolved rock and emitted Dissolved event");
    assert!(saw_blasts, "powder detonated during combined simulation");
    assert!(saw_grass && t.growth_looked_at() > 0, "damp dirt grew grass during combined simulation");
    assert!(t.flying().is_empty(), "thrown debris settled");

    // EditLog undo reverses every pixel/material edit across all four bays.
    assert!(t.can_undo_edits(mark));
    assert!(t.undo_edits(mark));
    let rock_restored = (4..20).flat_map(|x| (36..44).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Rock)).count();
    assert_eq!(rock_restored, rock_start, "acid-dissolved rock restored");
    assert!((49..72).all(|x| t.material_at(x, 34) == Some(Material::Dirt)), "sprouted grass restored to dirt");
    assert!((86..94).all(|x| t.material_at(x, 42) == Some(Material::Powder)), "detonated powder restored");
}
