//! Direct pure-CPU round-trip and validation tests for `World` subsystems (`Terrain`,
//! materials, `Fields`, thrown pixels, `Fragments`, `Tilemap`) and `Settings` distributed
//! World Save interfaces (zero GPU, zero `Headless`).

use voidlith::gfx::feedback::{Feedback, FeedbackBlend};
use voidlith::gfx::fluid::{FluidLook, FluidSettings};
use voidlith::gfx::fog::FogSettings;
use voidlith::gfx::volumetrics::VolumetricSettings;
use voidlith::gfx::{BufferView, DitherAnchor, DitherPattern, Gi, Scaling, ScreenFilters, SettingsSave};
use voidlith::prelude::*;
use voidlith::sim::StateHash;
use voidlith::world::cycles::Cycle;
use voidlith::world::fields::{DEFAULT_FIELD_REGIONS, Field, FieldChunkSave, Fields};
use voidlith::world::materials::{MAX_REACTIONS, MaterialDef, MaterialDefSave, Phase, Reaction, ReactionSave};
use voidlith::world::terrain::{FragmentSettings, FragmentsSave, TerrainMeta, TerrainSave};
use voidlith::world::thrown::{FlyingSave, MAX_THROWN};
use voidlith::world::tilemap::{FLIP_D, FLIP_H, FLIP_V, LayerDesc, SOLID, TileAnimation, TileChunkSave, TileFrame, TilemapSave, encode_cell};

#[test]
fn terrain_materials_fields_thrown_and_fragments_save_round_trips_and_rejects_invalid() {
    let mut src = Terrain::new(48, 32, Vec2::new(-16.0, 24.0), 7);
    src.bevel = 0.72;
    src.back_dim = 0.35;
    src.material_steps = 3;
    src.wind = -0.4;
    src.fire.sparks = 0.25;
    src.fire.needs_air = true;
    src.fire.smoke = 0.15;
    src.current.arcs = 0.3;
    src.current.arc_colour = [200, 240, 255];
    src.thrown.gravity = 0.22;
    src.thrown.solids = 0.5;
    src.set_field_capacity(4200);
    src.set_ambient_heat(11);

    // Redefine a built-in material (changing its anchor flag too) and add a custom material + reaction.
    let mut custom_wood = *src.material_def(Material::Wood);
    custom_wood.ignite_at = 36;
    custom_wood.anchor = true;
    assert!(src.redefine_material(Material::Wood, custom_wood));

    let ash = src
        .define_material(MaterialDef {
            colour: [145, 140, 138],
            anchor: true,
            ..MaterialDef::new("Ash", Phase::Powder, 90)
        })
        .expect("define custom material");
    assert!(src.add_reaction(Reaction {
        a: Material::Water,
        b: ash,
        chance: 0.25,
        a_becomes: Some(Material::Steam),
        b_becomes: None,
    }));

    src.generate_materials(|x, y| {
        if y >= 28 {
            Some(([60, 55, 50, 255], Material::Bedrock))
        } else if y >= 10 && x < 16 {
            Some(([120, 90, 60, 255], Material::Wood))
        } else if y >= 14 && x >= 16 && x < 32 {
            Some(([210, 185, 110, 255], Material::Sand))
        } else if y >= 18 && x >= 32 {
            Some(([40, 110, 220, 255], Material::Water))
        } else {
            None
        }
    });
    src.generate_back(|x, y| ((x + y) % 2 == 0).then_some([40, 44, 52]));

    // Enable Fragments detection, then explode & carve to populate flying pixels, marks, blasts, and fields.
    let mut frag_cfg = FragmentSettings::default();
    frag_cfg.search_pixels = 2048;
    frag_cfg.min_pixels = 4;
    frag_cfg.gravity = 0.2;
    src.set_fragments(Some(frag_cfg));
    assert!(src.fields.set(Field::Heat, 4, 12, 95));
    assert!(src.fields.set(Field::Moisture, 8, 14, 180));
    assert!(src.discharge(Vec2::new(18.5, 44.5), 200) > 0, "discharge should charge water");
    let thrown = src.explode(Vec2::new(8.0, 40.0), 6.0, 80, |_| {});
    assert!(thrown > 0, "blast should throw some pixels into flight");
    assert!(!src.flying().is_empty());

    let save = src.to_save();
    assert!(save.meta.fragments.is_some());
    assert!(!save.field_chunks.is_empty());
    assert!(!save.flying.is_empty());
    assert!(save.back_pixels.is_some());

    // Verify metadata and flying pixels serialize/deserialize cleanly through JSON.
    let meta_json = serde_json::to_string(&save.meta).unwrap();
    let decoded_meta: TerrainMeta = serde_json::from_str(&meta_json).unwrap();
    let flying_json = serde_json::to_string(&save.flying).unwrap();
    let decoded_flying: Vec<FlyingSave> = serde_json::from_str(&flying_json).unwrap();
    let decoded = TerrainSave { meta: decoded_meta, flying: decoded_flying, ..save.clone() };
    Terrain::check_save(&decoded).unwrap();

    // Direct `Fields` round-trip check as well.
    let fields_save = src.fields.to_save();
    Fields::check_save(&fields_save, 48, 32, src.fields.capacity() as u32).unwrap();

    // Restore into a completely different live terrain via `load_save`.
    let mut dst = Terrain::new(8, 8, Vec2::ZERO, 1);
    dst.keep_edits(128);
    dst.load_save(&decoded);

    assert_eq!(dst.to_save(), save);
    assert_eq!(dst.size(), (48, 32));
    assert_eq!(dst.origin, Vec2::new(-16.0, 24.0));
    assert_eq!(dst.layer, 7);
    assert_eq!(dst.bevel, 0.72);
    assert_eq!(dst.back_dim, 0.35);
    assert_eq!(dst.material_steps, 3);
    assert_eq!(dst.wind, -0.4);
    assert_eq!(dst.fire, src.fire);
    assert_eq!(dst.current, src.current);
    assert_eq!(dst.thrown, src.thrown);
    assert_eq!(dst.material_named("Ash"), Some(ash));
    assert!(dst.material_def(ash).anchor);
    assert!(dst.material_def(Material::Wood).anchor);
    assert_eq!(dst.material_def(Material::Wood).ignite_at, 36);
    assert_eq!(dst.fields.ambient_heat(), 11);
    assert_eq!(dst.fields.get(Field::Heat, 4, 12), src.fields.get(Field::Heat, 4, 12));
    assert_eq!(dst.fields.get(Field::Moisture, 8, 14), 180);
    assert_eq!(dst.fields.get(Field::Charge, 34, 20), src.fields.get(Field::Charge, 34, 20));
    assert!(dst.fields.get(Field::Charge, 34, 20) > 0);
    assert_eq!(dst.flying(), src.flying());
    assert_eq!(dst.back_pixel(0, 0), Some([40, 44, 52, 255]));
    assert_eq!(dst.fragments(), src.fragments());

    let hash_of = |t: &Terrain| {
        let mut h = StateHash::new();
        t.hash_into(&mut h);
        h.finish()
    };
    assert_eq!(hash_of(&dst), hash_of(&src));

    // Subsequent simulation ticks stay bit-identical.
    for tick in 1..=20u64 {
        let a = src.simulate(tick);
        let b = dst.simulate(tick);
        assert_eq!(a, b, "moved count diverged at tick {tick}");
        assert_eq!(hash_of(&dst), hash_of(&src), "state hash diverged at tick {tick}");
    }

    // Invalid payloads are rejected by `Terrain::check_save` without mutating `dst`.
    let before = dst.to_save();

    let mut zero_dim = save.clone();
    zero_dim.meta.size = (0, 32);
    assert!(Terrain::check_save(&zero_dim).is_err());

    let mut bad_px = save.clone();
    bad_px.pixels.pop();
    assert!(Terrain::check_save(&bad_px).is_err());

    let mut bad_mat = save.clone();
    bad_mat.materials.pop();
    assert!(Terrain::check_save(&bad_mat).is_err());

    let mut bad_back = save.clone();
    bad_back.back_pixels.as_mut().unwrap().pop();
    assert!(Terrain::check_save(&bad_back).is_err());

    let mut too_many_mats = save.clone();
    let sample_def: MaterialDefSave = save.meta.custom_materials[0].clone();
    too_many_mats.meta.custom_materials = vec![sample_def; Material::MAX];
    assert!(Terrain::check_save(&too_many_mats).is_err());

    let mut bad_redef = save.clone();
    bad_redef.meta.redefined_materials.push((63, save.meta.custom_materials[0].clone()));
    assert!(Terrain::check_save(&bad_redef).is_err());

    let mut too_many_rx = save.clone();
    too_many_rx.meta.reactions = Some(vec![
        ReactionSave { a: 1, b: 2, chance: 0.1, a_becomes: None, b_becomes: None };
        MAX_REACTIONS + 1
    ]);
    assert!(Terrain::check_save(&too_many_rx).is_err());

    let mut bad_region = save.clone();
    bad_region.field_chunks.push(FieldChunkSave { region: 9999, bytes: vec![0; 768] });
    assert!(Terrain::check_save(&bad_region).is_err());

    let mut dup_region = save.clone();
    dup_region.field_chunks.push(dup_region.field_chunks[0].clone());
    assert!(Terrain::check_save(&dup_region).is_err());

    let mut bad_chunk_len = save.clone();
    bad_chunk_len.field_chunks[0].bytes.pop();
    assert!(Terrain::check_save(&bad_chunk_len).is_err());

    let mut too_many_chunks = save.clone();
    too_many_chunks.meta.field_capacity = 1;
    too_many_chunks.field_chunks = (0..=DEFAULT_FIELD_REGIONS)
        .map(|r| FieldChunkSave { region: r as u32, bytes: vec![0; 768] })
        .collect();
    assert!(Fields::check_save(&too_many_chunks.field_chunks, 48, 32, 1).is_err());

    let mut too_many_flying = save.clone();
    too_many_flying.flying = vec![save.flying[0].clone(); MAX_THROWN + 1];
    assert!(Terrain::check_save(&too_many_flying).is_err());

    let mut nan_flying = save.clone();
    nan_flying.flying[0].vel[0] = f32::NAN;
    assert!(Terrain::check_save(&nan_flying).is_err());

    let mut bad_fragments = save.clone();
    let f: &mut FragmentsSave = bad_fragments.meta.fragments.as_mut().unwrap();
    f.cursor.cell = 9999;
    assert!(Terrain::check_save(&bad_fragments).is_err());

    assert_eq!(dst.to_save(), before);
}

#[test]
fn tilemap_save_round_trips_sparse_chunks_and_rejects_invalid_without_mutation() {
    // Build a world with two loaded tilemaps and an unloaded slot between them to verify
    // index preservation, sparse chunks (> CHUNK=256), animated tile collision clock, and edits.
    let mut world_src = World::new();
    let idx0 = world_src.add_tilemap(
        Vec2::new(16.0, -8.0),
        (260, 8),
        (8, 8),
        vec![
            LayerDesc { name: "ground".into(), layer: 10, ..Default::default() },
            LayerDesc { name: "decor".into(), layer: 12, parallax: Vec2::new(0.5, 0.75), offset: Vec2::new(3.0, -4.0), opacity: 0.75, visible: false, ..Default::default() },
        ],
        Vec::new(),
    );
    let idx_unloaded = world_src.add_tilemap(Vec2::ZERO, (4, 4), (8, 8), vec![LayerDesc { name: "tmp".into(), ..Default::default() }], Vec::new());
    let idx2 = world_src.add_tilemap(Vec2::new(64.0, 32.0), (4, 4), (16, 16), vec![LayerDesc { name: "walls".into(), ..Default::default() }], Vec::new());
    let _ = world_src.unload_tilemap(idx_unloaded);

    let tile_a = encode_cell(Some(Sprite(5)), FLIP_H | FLIP_D, true);
    let tile_b = encode_cell(Some(Sprite(9)), FLIP_V, false);
    let anim_tile = encode_cell(Some(Sprite(12)), 0, false);

    world_src.tilemaps[idx0].set_cell(0, 2, 3, tile_a);
    // Write into chunk 1 (x >= 256) so sparse multi-chunk serialization is exercised.
    world_src.tilemaps[idx0].set_cell(0, 258, 5, tile_b);
    world_src.tilemaps[idx0].set_cell(1, 1, 1, tile_b);
    world_src.tilemaps[idx0].set_cell(0, 4, 4, anim_tile);
    world_src.tilemaps[idx0].set_animations(&[TileAnimation {
        tile: Sprite(12),
        frames: vec![TileFrame { sprite: Sprite(12), ms: 100, solid: false }, TileFrame { sprite: Sprite(13), ms: 100, solid: true }],
    }]);
    world_src.tilemaps[idx0].set_anim_clock(150);
    assert!(world_src.tilemaps[idx0].solid_at(4, 4));
    world_src.tilemaps[idx2].set_cell(0, 1, 2, encode_cell(Some(Sprite(3)), 0, true));

    let saves = Tilemap::save_all(&world_src.tilemaps);
    assert_eq!(saves.len(), 2);
    assert_eq!(saves[0].index, idx0);
    assert_eq!(saves[1].index, idx2);

    // Round-trip through JSON.
    let json = serde_json::to_string(&saves).unwrap();
    let decoded: Vec<TilemapSave> = serde_json::from_str(&json).unwrap();

    // Destination world has matching loaded slots with different origins, visibility, and cells.
    let mut world_dst = World::new();
    let d0 = world_dst.add_tilemap(
        Vec2::ZERO,
        (260, 8),
        (8, 8),
        vec![
            LayerDesc { name: "ground".into(), layer: 10, ..Default::default() },
            LayerDesc { name: "decor".into(), layer: 12, ..Default::default() },
        ],
        Vec::new(),
    );
    let d_unloaded = world_dst.add_tilemap(Vec2::ZERO, (4, 4), (8, 8), vec![LayerDesc { name: "tmp".into(), ..Default::default() }], Vec::new());
    let d2 = world_dst.add_tilemap(Vec2::ZERO, (4, 4), (16, 16), vec![LayerDesc { name: "walls".into(), ..Default::default() }], Vec::new());
    let _ = world_dst.unload_tilemap(d_unloaded);
    world_dst.tilemaps[d0].set_animations(&[TileAnimation {
        tile: Sprite(12),
        frames: vec![TileFrame { sprite: Sprite(12), ms: 100, solid: false }, TileFrame { sprite: Sprite(13), ms: 100, solid: true }],
    }]);
    world_dst.tilemaps[d0].set_cell(0, 0, 0, encode_cell(Some(Sprite(1)), 0, true));

    Tilemap::check_all(&world_dst.tilemaps, &decoded).unwrap();
    Tilemap::load_all(&mut world_dst.tilemaps, &decoded, 150);

    assert_eq!(Tilemap::save_all(&world_dst.tilemaps), saves);
    assert_eq!(world_dst.tilemaps[d0].origin, Vec2::new(16.0, -8.0));
    assert_eq!(world_dst.tilemaps[d0].cell(0, 0, 0), 0);
    assert_eq!(world_dst.tilemaps[d0].cell(0, 2, 3), tile_a);
    assert_eq!(world_dst.tilemaps[d0].cell(0, 258, 5), tile_b);
    assert!(!world_dst.tilemaps[d0].layers[1].visible);
    assert_eq!(world_dst.tilemaps[d0].layers[1].opacity, 0.75);
    assert_eq!(world_dst.tilemaps[d0].layers[1].parallax, Vec2::new(0.5, 0.75));
    assert_eq!(world_dst.tilemaps[d0].layers[1].offset, Vec2::new(3.0, -4.0));
    assert!(world_dst.tilemaps[d0].solid_at(2, 3));
    assert!(world_dst.tilemaps[d0].solid_at(4, 4), "anim_ms clock restored for collision");
    assert_eq!(world_dst.tilemaps[d2].cell(0, 1, 2), encode_cell(Some(Sprite(3)), 0, true));

    let hash_of = |m: &Tilemap| {
        let mut h = StateHash::new();
        m.hash_into(&mut h);
        h.finish()
    };
    assert_eq!(hash_of(&world_dst.tilemaps[d0]), hash_of(&world_src.tilemaps[idx0]));
    assert_eq!(hash_of(&world_dst.tilemaps[d2]), hash_of(&world_src.tilemaps[idx2]));

    // Invalid payloads are rejected by `check_all` / `check_save` without mutating `world_dst`.
    let before = Tilemap::save_all(&world_dst.tilemaps);

    // Wrong count of loaded tilemaps.
    assert!(Tilemap::check_all(&world_dst.tilemaps, &saves[..1]).is_err());

    // Duplicate slot index.
    let dup_slot = vec![saves[0].clone(), saves[0].clone()];
    assert!(Tilemap::check_all(&world_dst.tilemaps, &dup_slot).is_err());

    // Reference to unloaded slot.
    let mut unloaded_ref = saves.clone();
    unloaded_ref[1].index = d_unloaded;
    assert!(Tilemap::check_all(&world_dst.tilemaps, &unloaded_ref).is_err());

    // Size mismatch.
    let mut bad_size = saves[0].clone();
    bad_size.size = (100, 8);
    assert!(world_dst.tilemaps[d0].check_save(&bad_size).is_err());

    // Tile size mismatch.
    let mut bad_tile = saves[0].clone();
    bad_tile.tile_size = (16, 16);
    assert!(world_dst.tilemaps[d0].check_save(&bad_tile).is_err());

    // Start coordinate mismatch.
    let mut bad_start = saves[0].clone();
    bad_start.start = (-1, 0);
    assert!(world_dst.tilemaps[d0].check_save(&bad_start).is_err());

    // Owned tiles length mismatch.
    let mut bad_tiles = saves[0].clone();
    bad_tiles.tiles = vec![1, 2, 3];
    assert!(world_dst.tilemaps[d0].check_save(&bad_tiles).is_err());

    // Layer count mismatch.
    let mut bad_layers = saves[0].clone();
    bad_layers.layers.pop();
    assert!(world_dst.tilemaps[d0].check_save(&bad_layers).is_err());

    // Chunk index out of range.
    let mut bad_chunk = saves[0].clone();
    bad_chunk.layers[0].chunks.push(TileChunkSave { chunk_index: 99, cells: vec![0; 32] });
    assert!(world_dst.tilemaps[d0].check_save(&bad_chunk).is_err());

    // Duplicate chunk index.
    let mut dup_chunk = saves[0].clone();
    let first_chunk = dup_chunk.layers[0].chunks[0].clone();
    dup_chunk.layers[0].chunks.push(first_chunk);
    assert!(world_dst.tilemaps[d0].check_save(&dup_chunk).is_err());

    // Wrong cell count in chunk.
    let mut bad_cells = saves[0].clone();
    bad_cells.layers[0].chunks[0].cells.pop();
    assert!(world_dst.tilemaps[d0].check_save(&bad_cells).is_err());

    assert_eq!(Tilemap::save_all(&world_dst.tilemaps), before);
    let _ = SOLID;
}

#[test]
fn settings_save_round_trips_and_preserves_local_display_prefs() {
    let mut src = Settings::default();
    src.scaling = Scaling::Stretch;
    src.show_stats = true;
    src.gpu_timings = true;
    src.buffer_view = BufferView::Lit;

    src.lighting = true;
    src.ambient = Color::linear(0.1, 0.2, 0.3);
    src.ambient_bottom = Some(Color::linear(0.4, 0.5, 0.6));
    src.sky_top = Color::linear(0.05, 0.1, 0.25);
    src.sky_bottom = Color::linear(0.2, 0.3, 0.45);
    src.emissive_scale = 1.75;
    src.light_bands = 6.0;
    src.penetration = 9.5;
    src.dither = 0.6;
    src.dither_bias = 0.08;
    src.dither_hold = 0.02;
    src.dither_pattern = DitherPattern::BlueNoise;
    src.dither_anchor = DitherAnchor::Screen;
    src.bloom = 0.45;
    src.bloom_threshold = 0.9;
    src.gi = Gi::RadianceCascades { cascades: 4, interval: 2.5, strength: 0.8, bounce: 0.35 };
    src.fluid = Some(FluidSettings {
        half: true,
        iterations: 12,
        buoyancy: 0.4,
        keep_dye: 0.96,
        keep_velocity: 0.98,
        wind: 0.3,
        liquid_push: 0.4,
        look: FluidLook {
            thin: Color::linear(0.1, 0.2, 0.3),
            thick: Color::linear(0.4, 0.5, 0.6),
            warm: Color::linear(0.7, 0.3, 0.1),
            hot: Color::linear(1.0, 0.9, 0.5),
            opacity: 0.85,
            glow: 0.5,
            lit: false,
            gi_emit: 0.25,
            smoke_occlude: 0.7,
        },
    });
    src.trail_ticks = 5.0;
    src.ramp_lighting = 0.65;
    src.reduce_flashes = true;
    src.wind = Vec2::new(1.25, -0.5);
    src.gust = 0.3;
    src.gust_length = 200.0;
    src.gust_speed = 0.025;
    src.cycles = vec![Cycle { ramp: 2, speed: 4.0, reverse: true, blend: false }];
    src.volumetrics = VolumetricSettings {
        enabled: true,
        steps: 24,
        density: 0.7,
        dust_strength: 0.4,
        dust_scale: 1.5,
        dust_speed: 0.2,
        bands: 5,
        sun_volumetric: 0.6,
        moon_volumetric: 0.3,
    };
    src.specular_strength = 0.8;
    src.specular_shininess = 40.0;
    src.rim_strength = 0.5;
    src.wet_gloss = 0.9;
    src.ao_strength = 0.4;
    src.ao_radius = 12.0;
    src.ao_bias = Vec2::new(1.0, -2.0);
    src.screen_filters = ScreenFilters {
        crt_scanlines: 0.3,
        crt_mask: 0.2,
        crt_curvature: 0.1,
        chromatic_aberration: 0.15,
        vignette: 0.25,
        affect_ui: false,
    };
    src.feedback = Feedback {
        decay: 0.85,
        zoom: 1.02,
        center: Vec2::new(0.4, 0.6),
        offset: Vec2::new(2.0, -1.0),
        threshold: 0.5,
        tint: Color::linear(0.9, 0.8, 1.0),
        world_locked: true,
        blend: FeedbackBlend::Add,
    };
    src.clean_rotation = true;
    src.fog = FogSettings {
        enabled: true,
        unexplored_color: Color::linear(0.02, 0.03, 0.04),
        explored_tint: Color::linear(0.3, 0.35, 0.4),
        explored_desaturate: 0.6,
        penetration: 5.0,
        soft_edge: 3.0,
    };

    let save = src.to_save();
    let json = serde_json::to_string(&save).unwrap();
    let decoded: SettingsSave = serde_json::from_str(&json).unwrap();
    Settings::check_save(&decoded).unwrap();

    // Target has distinct local display/debug prefs which MUST be preserved across `apply_save`.
    let mut dst = Settings::default();
    dst.scaling = Scaling::Fit;
    dst.show_stats = false;
    dst.gpu_timings = false;
    dst.buffer_view = BufferView::Albedo;

    dst.apply_save(&decoded);
    assert_eq!(dst.to_save(), save);
    assert_eq!(dst.scaling, Scaling::Fit);
    assert!(!dst.show_stats);
    assert!(!dst.gpu_timings);
    assert_eq!(dst.buffer_view, BufferView::Albedo);
    assert!(dst.lighting);
    assert_eq!(dst.wind, Vec2::new(1.25, -0.5));
    assert_eq!(dst.cycles.len(), 1);
    assert_eq!(dst.feedback.blend, FeedbackBlend::Add);
    assert!(dst.fog.enabled);

    // Invalid (non-finite) settings payload is rejected without mutating `dst`.
    let before = dst.to_save();
    let mut bad = save.clone();
    bad.wind[0] = f32::NAN;
    assert!(Settings::check_save(&bad).is_err());
    assert_eq!(dst.to_save(), before);
}

#[test]
fn settings_save_from_before_the_fluid_wind_takes_the_default_and_does_not_write_it() {
    let mut src = Settings::default();
    src.fluid = Some(FluidSettings { wind: 0.3, liquid_push: 0.5, ..Default::default() });
    let mut old = serde_json::to_value(src.to_save()).unwrap();
    for field in ["wind", "liquid_push"] {
        assert!(old["fluid"].as_object_mut().unwrap().remove(field).is_some(), "{field}");
    }
    let old: SettingsSave = serde_json::from_value(old).unwrap();
    let fluid = old.fluid.as_ref().unwrap();
    assert_eq!((fluid.wind, fluid.liquid_push), (FluidSettings::default().wind, FluidSettings::default().liquid_push));
    for field in ["wind", "liquid_push"] {
        assert!(serde_json::to_value(&old).unwrap()["fluid"].get(field).is_none(), "{field}");
    }
}

#[test]
fn wave_field_save_round_trips_and_rejects_invalid_without_mutation() {
    use voidlith::save::{WaveFieldSave, WaveImpulseSave};
    use voidlith::world::waves::{MAX_WAVES, WaveField, WaveImpulse};

    let mut src = WaveField::new();
    src.wave(Vec2::new(24.0, 48.0), 2.0, 32.0);
    src.push(WaveImpulse {
        pos: Vec2::new(64.0, 48.0),
        amplitude: 3.5,
        speed: 1.75,
        wavelength: 14.0,
        radius: 40.0,
        age: 6.25,
        decay_ticks: 60.0,
        material: Material::Water.id(),
    });

    let save: WaveFieldSave = src.to_save();
    let json = serde_json::to_string(&save).unwrap();
    let decoded: WaveFieldSave = serde_json::from_str(&json).unwrap();
    WaveField::check_save(&decoded).unwrap();

    let mut dst = WaveField::new();
    dst.wave(Vec2::new(5.0, 5.0), 0.75, 10.0);
    dst.load_save(&decoded);
    assert_eq!(dst, src);

    let hash_of = |w: &WaveField| {
        let mut h = StateHash::new();
        w.hash_into(&mut h);
        h.finish()
    };
    assert_eq!(hash_of(&dst), hash_of(&src));

    // Invalid payloads are rejected without mutating `dst`.
    let before = dst.to_save();
    let mut too_many = save.clone();
    too_many.impulses = vec![save.impulses[0].clone(); MAX_WAVES + 1];
    assert!(WaveField::check_save(&too_many).is_err());

    let mut neg_age = save.clone();
    neg_age.impulses[0].age = -0.5;
    assert!(WaveField::check_save(&neg_age).is_err());

    let mut bad_rad = save.clone();
    bad_rad.impulses[0].radius = 0.0;
    assert!(WaveField::check_save(&bad_rad).is_err());

    let mut nan_pos = save.clone();
    nan_pos.impulses[0] = WaveImpulseSave { pos: [f32::NAN, 10.0], ..save.impulses[0].clone() };
    assert!(WaveField::check_save(&nan_pos).is_err());

    assert_eq!(dst.to_save(), before);
}
