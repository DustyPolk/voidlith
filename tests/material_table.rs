//! The material table (SPEC.md section 13.3): materials are rows of plain
//! data, the six built in reproduce the rules they had, and a game can define its own.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::save::LiquidSurfaceSave;
use voidlith::sim::StateHash;
use voidlith::world::materials::{LiquidSurface, MaterialDef, Phase};

#[derive(Clone)]
struct Empty;

impl Empty {
    fn init(_: &mut Ctx) -> Self {
        Empty
    }
}

impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

fn game() -> HeadlessGame<Empty> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    HeadlessGame::new(&cfg, 1, Empty::init).unwrap()
}

const ROCK: [u8; 4] = [90, 80, 70, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const FLAME: [u8; 4] = [255, 128, 32, 64];

fn terrain_hash(t: &Terrain) -> u64 {
    let mut hash = StateHash::new();
    t.hash_into(&mut hash);
    hash.finish()
}

/// A busy scene with every built-in material at work: a sand hill over a water basin, a
/// wooden frame alight at one end, a bedrock floor, and rock walls with holes. Returns
/// one number for the terrain at every 25th tick of 600, so that any change in how any
/// material moves changes it.
fn busy_scene_hashes(lit: bool) -> u64 {
    let mut world = World::new();
    let t = world.create_terrain(160, 96, Vec2::ZERO, 10);
    // Unlit, wood that does not soak, as before item 28, so that the hash recorded before
    // the table still holds: water stands on one leg of the frame.
    if !lit {
        t.redefine_material(Material::Wood, MaterialDef { absorbs: 0, ..*t.material_def(Material::Wood) });
    }
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32, y as i32);
        if y >= 92 {
            return Some((ROCK, Material::Bedrock));
        }
        // Basin walls with a gap low in the left one.
        if (x == 20 || x == 100) && y > 60 && !(x == 20 && (80..83).contains(&y)) {
            return Some((ROCK, Material::Rock));
        }
        if (21..100).contains(&x) && (70..92).contains(&y) && (x + y) % 5 != 0 {
            return Some((WATER, Material::Water));
        }
        // A hill of sand above the basin, with holes in it.
        if (40 - (x - 60).abs()).max(0) > 30 - y && y < 40 && (x * 7 + y * 3) % 11 != 0 {
            return Some((SAND, Material::Sand));
        }
        // A wooden frame on the right, alight at its left end, with water above one leg.
        if (110..150).contains(&x) && (y == 50 || ((x == 110 || x == 149) && (50..92).contains(&y))) {
            return Some(if lit && x < 113 && y == 50 { (FLAME, Material::Fire) } else { (WOOD, Material::Wood) });
        }
        if (145..150).contains(&x) && (44..50).contains(&y) {
            return Some((WATER, Material::Water));
        }
        if (125..135).contains(&x) && (40..50).contains(&y) {
            return Some((SAND, Material::Sand));
        }
        None
    });
    let mut all = StateHash::new();
    for tick in 0..600 {
        t.simulate(tick);
        if tick % 25 == 0 {
            all.write_pod(&terrain_hash(t));
        }
    }
    all.finish()
}

#[test]
fn the_built_in_materials_move_exactly_as_they_did_before_the_table() {
    // The scene with nothing alight, recorded with the code before fire was driven by heat
    // and it gives the same hash as the rules written in code before the table.
    assert_eq!(busy_scene_hashes(false), 420_585_824_861_971_795);
    // Alight. Before fire was driven by heat this was 6,005,424,179,318,762,983, recorded with the rules
    // written in code; fire by heat moves fire differently on purpose, and gave
    // 2,467,577,822,203,761,719; once materials changed with heat, the water that puts the frame out boiled
    // away as steam, 448,648,938,037,741,518. Now heat also crosses gaps of a
    // pixel and solids cool by themselves only where they touch empty space,
    // 16,336,010,988,338,234,229. Since item 28 wood soaks up the water standing on it, and
    // heat beyond what drying takes is kept, 13,681,243,460,060,962,765. Since wet passing
    // between pixels no longer makes moisture where rounding gave away more than a pixel
    // held, and the hash takes chunks in the order the heat step uses, this is the hash.
    assert_eq!(busy_scene_hashes(true), 11_556_746_614_009_519_799);
}

const OIL: [u8; 4] = [60, 50, 30, 255];
const BRINE: [u8; 4] = [30, 80, 120, 255];
const GRIT: [u8; 4] = [150, 150, 150, 255];

/// Counts each kind of pixel in a column band, from the top down, as a string of letters:
/// what lies over what.
fn layers(t: &Terrain, x: i32, h: i32, names: &[(Material, char)]) -> String {
    let mut out = String::new();
    for y in 0..h {
        let c = match t.material_at(x, y) {
            None => continue,
            Some(m) => names.iter().find(|(n, _)| *n == m).map_or('?', |(_, c)| *c),
        };
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

fn settle(t: &mut Terrain) -> u64 {
    for tick in 0..20_000 {
        if t.awake_regions() == 0 {
            return tick;
        }
        t.simulate(tick);
    }
    panic!("never came to rest");
}

#[test]
fn a_lighter_liquid_floats_on_water_and_a_heavier_one_sinks_through_it() {
    let mut world = World::new();
    let t = world.create_terrain(40, 40, Vec2::ZERO, 10);
    let oil = t.define_material(MaterialDef::new("oil", Phase::Liquid, 80)).unwrap();
    let brine = t.define_material(MaterialDef::new("brine", Phase::Liquid, 130)).unwrap();
    assert_eq!(t.material_def(oil).phase, Phase::Liquid);
    // A basin with oil at the bottom, water in the middle and brine on top: upside down.
    t.generate_materials(|x, y| {
        if x == 0 || x == 39 || y == 39 {
            Some((ROCK, Material::Rock))
        } else if y >= 30 {
            Some((OIL, oil))
        } else if y >= 20 {
            Some((WATER, Material::Water))
        } else if y >= 10 {
            Some((BRINE, brine))
        } else {
            None
        }
    });
    // A liquid is stored as a liquid whatever solidity it was asked for.
    assert!(!t.solid_at(20, 35) && t.liquid_at(20, 35));
    settle(t);
    let names = [(oil, 'o'), (Material::Water, 'w'), (brine, 'b'), (Material::Rock, '#')];
    for x in [5, 20, 34] {
        assert_eq!(layers(t, x, 40, &names), "owb#", "column {x}: oil over water over brine");
    }
    // Nothing was lost on the way.
    let count = |m: Material| (0..40).flat_map(|y| (0..40).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(m)).count();
    assert_eq!((count(oil), count(Material::Water), count(brine)), (38 * 9, 38 * 10, 38 * 10));
}

#[test]
fn a_game_defined_powder_piles_like_sand_and_floats_if_lighter_than_water() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    let grit = t.define_material(MaterialDef::new("grit", Phase::Powder, 150)).unwrap();
    let dust = t.define_material(MaterialDef::new("dust", Phase::Powder, 40)).unwrap();
    // A column of grit over a rock floor, and dust over a pool.
    t.generate_materials(|x, y| {
        if y == 63 {
            Some((ROCK, Material::Rock))
        } else if (30..33).contains(&x) && y < 40 {
            Some((GRIT, grit))
        } else if x >= 70 && (55..63).contains(&y) {
            Some((WATER, Material::Water))
        } else if x >= 80 && (45..50).contains(&y) {
            Some((GRIT, dust))
        } else if x == 69 && y >= 50 {
            Some((ROCK, Material::Rock))
        } else {
            None
        }
    });
    settle(t);
    // The grit settled as a pile no steeper than one in one, nothing in the air.
    let height = |x: i32| (0..63).find(|&y| t.material_at(x, y) == Some(grit)).map_or(0, |top| 63 - top);
    for x in 1..66 {
        assert!((height(x) - height(x + 1)).abs() <= 1, "a step steeper than one in one at {x}");
    }
    assert!(height(31) > 5, "it piled up");
    // The dust lies on the water, which stayed under it.
    let names = [(dust, 'd'), (Material::Water, 'w'), (Material::Rock, '#')];
    assert_eq!(layers(t, 85, 64, &names), "dw#");
}

#[test]
fn the_table_holds_sixty_four_materials_and_refuses_a_sixty_fifth() {
    let mut world = World::new();
    let t = world.create_terrain(8, 8, Vec2::ZERO, 10);
    // Twenty-two built in: rock, sand, water, wood, fire, bedrock, smoke, steam, grass,
    // burning grass, ice, glass, lava, metal, dirt, mud, oil, burning oil, acid, fumes,
    // powder and snow.
    assert_eq!(t.material_count(), 22);
    assert_eq!(t.material_def(Material::Bedrock).hardness, 255);
    assert_eq!(t.material_def(Material::Smoke).phase, Phase::Gas);
    for i in 22..Material::MAX {
        let m = t.define_material(MaterialDef::new("filler", Phase::Static, 100)).unwrap();
        assert_eq!(m.id() as usize, i);
    }
    assert_eq!(t.define_material(MaterialDef::new("one too many", Phase::Static, 100)), None);
    assert_eq!(t.material_count(), Material::MAX);
}

#[test]
fn a_material_harder_than_anything_cannot_be_dug() {
    let mut world = World::new();
    let t = world.create_terrain(20, 20, Vec2::ZERO, 10);
    let steel = t.define_material(MaterialDef { hardness: 255, ..MaterialDef::new("steel", Phase::Static, 250) }).unwrap();
    t.generate_materials(|x, _| Some((ROCK, if x < 10 { steel } else { Material::Rock })));
    let mut removed = 0;
    t.carve_circle(Vec2::new(10.0, 10.0), 6.0, |_| removed += 1);
    assert!(removed > 0);
    assert_eq!(t.material_at(7, 10), Some(steel));
    assert_eq!(t.material_at(13, 10), None);
}

/// A room with a grey back wall and five columns of liquid or rock, all of one colour,
/// drawn once. Returns the headless renderer to read buffers from.
fn liquid_room(columns: impl FnOnce(&mut Terrain) -> [Material; 5]) -> voidlith::headless::Headless {
    let cfg = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = voidlith::headless::Headless::new(cfg, 1).unwrap();
    let r = &mut h.renderer;
    r.settings.liquid_waves = 0.0;
    let t = h.world.create_terrain(64, 36, Vec2::ZERO, 10);
    let mats = columns(t);
    t.generate_materials(|x, y| {
        if y >= 34 {
            return Some((ROCK, Material::Rock));
        }
        // Five columns ten pixels wide, liquid held in place by the floor and by rock walls.
        let (col, at) = ((x / 12) as usize, x % 12);
        if col < 5 && y >= 6 {
            return if at == 0 || at == 11 { Some((ROCK, Material::Rock)) } else { Some((WATER, mats[col])) };
        }
        None
    });
    t.back_dim = 1.0;
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([200, 200, 200]));
    let mut f = r.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    h.render();
    h
}

fn albedo_at(h: &voidlith::headless::Headless, x: u32, y: u32) -> [u8; 3] {
    let img = h.renderer.read_buffer(BufferView::Albedo);
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

#[test]
fn water_is_drawn_exactly_as_before_the_material_texture() {
    let h = liquid_room(|_| [Material::Water; 5]);
    let img = h.renderer.read_buffer(BufferView::Albedo);
    let mut hash = StateHash::new();
    hash.write(&img.2);
    // Recorded before the terrain shader read the material texture, when water's 35% was a
    // number in the shader.
    let expected: u64 = 9_626_609_241_943_720_129;
    assert_eq!(hash.finish(), expected);
}

#[test]
fn a_liquid_is_drawn_at_the_opacity_its_row_gives() {
    let h = liquid_room(|t| {
        let clear = t.define_material(MaterialDef { opacity: 0.0, ..MaterialDef::new("clear", Phase::Liquid, 90) }).unwrap();
        let faint = t.define_material(MaterialDef { opacity: 0.2, ..MaterialDef::new("faint", Phase::Liquid, 90) }).unwrap();
        let thick = t.define_material(MaterialDef { opacity: 1.0, ..MaterialDef::new("thick", Phase::Liquid, 90) }).unwrap();
        [Material::Water, clear, faint, thick, Material::Rock]
    });
    std::fs::create_dir_all("target/shots/23").unwrap();
    h.save_final("target/shots/23/liquids_by_opacity.png").unwrap();
    // A pixel in the middle of each column, below the lighter surface row, and the bare
    // wall above the columns.
    let at = |col: u32| albedo_at(&h, col * 12 + 6, 20);
    let wall = albedo_at(&h, 6, 2);
    let (water, clear, faint, thick, rock) = (at(0), at(1), at(2), at(3), at(4));
    // Fully clear shows the wall as it is; fully thick shows the liquid's colour exactly as
    // rock of that colour is drawn.
    assert_eq!(clear, wall);
    assert_eq!(thick, [WATER[0], WATER[1], WATER[2]]);
    assert_eq!(rock, thick, "rock of the same colour is drawn the same");
    // In between, each channel lies between the two, and fainter is nearer the wall.
    for c in 0..3 {
        let (lo, hi) = (thick[c].min(wall[c]), thick[c].max(wall[c]));
        assert!((lo..=hi).contains(&faint[c]) && (lo..=hi).contains(&water[c]), "channel {c}: {faint:?} {water:?}");
        assert!(faint[c].abs_diff(wall[c]) < water[c].abs_diff(wall[c]), "channel {c}: faint {faint:?} water {water:?} wall {wall:?}");
    }
    // None of them is an occluder.
    let mat = h.renderer.read_buffer(BufferView::Material);
    for col in 0..4 {
        let i = ((20 * mat.0 + col * 12 + 6) * 4) as usize;
        assert_eq!(mat.2[i + 1], 0, "column {col} writes no occluder");
    }
}

#[test]
fn only_the_rectangle_that_changed_is_uploaded() {
    let mut h = game();
    h.engine.world.create_terrain(200, 100, Vec2::ZERO, 10).generate(|_, y| (y > 50).then_some(ROCK));
    h.step();
    let t = h.engine.world.terrain.as_ref().unwrap();
    assert_eq!(t.last_upload(), 200 * 100, "the first frame sends the whole terrain");
    h.step();
    assert_eq!(h.engine.world.terrain.as_ref().unwrap().last_upload(), 0, "a frame with no edit sends nothing");
    h.engine.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(100.0, 60.0), 4.0, |_| {});
    h.step();
    let sent = h.engine.world.terrain.as_ref().unwrap().last_upload();
    assert!(sent > 0 && sent <= 10 * 10, "a hole of radius 4 sends at most a 10 by 10 box, sent {sent}");
}

#[test]
fn liquid_surface_profiles_derivation_and_world_save_round_trip() {
    let mut world = World::new();
    let t = world.create_terrain(32, 24, Vec2::ZERO, 10);

    // Built-in liquids expose distinct cohesive LiquidSurface profiles.
    let water = t.material_def(Material::Water).effective_liquid_surface();
    let lava = t.material_def(Material::Lava).effective_liquid_surface();
    let oil = t.material_def(Material::Oil).effective_liquid_surface();
    let acid = t.material_def(Material::Acid).effective_liquid_surface();
    assert_eq!(lava.meniscus, 0.0);
    assert_eq!(lava.gloss, 0.0);
    assert!(lava.emissive_crest > 0.2);
    assert!(oil.gloss > water.gloss);
    assert!(acid.fizz > 0.5);
    assert!(lava.impulse_speed < water.impulse_speed && lava.impulse_damping > water.impulse_damping);
    assert!(oil.impulse_speed < water.impulse_speed && oil.impulse_damping > water.impulse_damping);

    // Custom liquid derives sensible parameters from drag & glow, and supports `.surface(...)` override.
    let slime_def = MaterialDef { drag: 0.65, glow: 0.0, ..MaterialDef::new("Slime", Phase::Liquid, 130) };
    let plasma_def = MaterialDef { drag: 0.30, glow: 0.9, ..MaterialDef::new("Plasma", Phase::Liquid, 110) };
    let custom_surface = LiquidSurface { idle_amp: 0.45, fizz: 0.9, gloss: 0.85, ..LiquidSurface::WATER };
    let tonic_def = MaterialDef::new("Tonic", Phase::Liquid, 102).surface(custom_surface);

    let slime = t.define_material(slime_def).unwrap();
    let plasma = t.define_material(plasma_def).unwrap();
    let tonic = t.define_material(tonic_def).unwrap();

    let s_slime = t.material_def(slime).effective_liquid_surface();
    let s_plasma = t.material_def(plasma).effective_liquid_surface();
    assert!(s_slime.idle_speed < water.idle_speed && s_slime.impulse_damping > water.impulse_damping);
    assert_eq!(s_plasma.meniscus, 0.0);
    assert_eq!(s_plasma.gloss, 0.0);
    assert!(s_plasma.emissive_crest > 0.25);
    assert_eq!(t.material_def(tonic).effective_liquid_surface(), custom_surface);

    // Redefining Water with a custom LiquidSurface persists through TerrainSave.
    let fast_water = LiquidSurface { idle_speed: 1.8, impulse_speed: 1.5, ..LiquidSurface::WATER };
    t.redefine_material(Material::Water, t.material_def(Material::Water).surface(fast_water));

    let save = t.to_save();
    Terrain::check_save(&save).unwrap();
    // Auto-derived custom materials omit liquid_surface on disk; explicit overrides write LiquidSurfaceSave.
    let slime_save = save.meta.custom_materials.iter().find(|m| m.name == "Slime").unwrap();
    let tonic_save = save.meta.custom_materials.iter().find(|m| m.name == "Tonic").unwrap();
    assert!(slime_save.liquid_surface.is_none());
    let tonic_ls: &LiquidSurfaceSave = tonic_save.liquid_surface.as_ref().unwrap();
    assert_eq!(LiquidSurface::from_save(tonic_ls), custom_surface);

    // Round-trip into a fresh Terrain.
    let mut world2 = World::new();
    let t2 = world2.create_terrain(8, 8, Vec2::ZERO, 10);
    t2.load_save(&save);
    assert_eq!(t2.material_def(slime).liquid_surface, None);
    assert_eq!(t2.material_def(tonic).liquid_surface, Some(custom_surface));
    assert_eq!(t2.material_def(Material::Water).liquid_surface, Some(fast_water));

    // Invalid (NaN / Inf / negative) saved surface values are rejected without mutating live terrain.
    let before = t2.to_save();
    for bad_val in [f32::NAN, f32::INFINITY, -1.0] {
        let mut bad = save.clone();
        bad.meta.custom_materials.iter_mut().find(|m| m.name == "Tonic").unwrap().liquid_surface.as_mut().unwrap().fizz = bad_val;
        assert!(Terrain::check_save(&bad).is_err());
    }
    assert_eq!(t2.to_save(), before);
}

