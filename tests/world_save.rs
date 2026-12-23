//! CPU `WorldSave`, `Game::save_state` / `Game::load_state`, and atomic `Engine::load_world`
//! integration tests.

use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::assets::SpriteSheet;
use voidlith::gfx::{BufferView, DitherAnchor, DitherPattern, Gi, Scaling};
use voidlith::gfx::particles::Burst;
use voidlith::input::{InputFrame, InputTrack};
use voidlith::save::{SAVE_FORMAT_VERSION, WorldSave, from_json, to_json};
use voidlith::sim::StateHash;
use voidlith::sim::actors::HookArg;
use voidlith::sim::bubbles::{BubbleShape, BubbleVisual};
use voidlith::sim::fx::{BurstFx, ScriptPrim, ScriptPrimKind};
use voidlith::sim::lights::LightId;
use voidlith::sim::transition::Transition;
use voidlith::sim::weather::Climate;
use voidlith::world::cycles::Cycle;
use voidlith::world::materials::{MaterialDef, Phase, Reaction};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

/// Flip sheet registration order on `init` to verify name-based sheet resolution across sessions.
static REVERSE_SHEETS: AtomicBool = AtomicBool::new(false);
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct FullPayload {
    room: u32,
    score: u64,
    dug_pixels: u32,
    hero: Option<f64>,
    bots: Vec<f64>,
    echo_actor: Option<f64>,
    torch_light: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
struct MultiRoomGame {
    room: u32,
    score: u64,
    dug_pixels: u32,
    hero: Option<ActorId>,
    bots: Vec<ActorId>,
    echo_actor: Option<ActorId>,
    torch_light: Option<LightId>,
    custom_mat: Material,
    reject_version: Option<String>,
}

fn make_sheet(frames: usize, ms: u32) -> SpriteSheet {
    SpriteSheet {
        frames: vec![Sprite::WHITE; frames],
        durations_ms: vec![ms; frames],
        size: (8, 8),
        ..Default::default()
    }
}

#[cfg(feature = "lua")]
const WALKER_SCRIPT: &str = r#"
return {
    spawn = function(a)
        a.vars.steps = 0
        a.vars.active = true
        a.vars.home = vector(a.x, a.y, 0)
    end,
    tick = function(a)
        a.vars.steps = (a.vars.steps or 0) + 1
        if (a.vars.steps % 23) == 0 then
            a.vx = -a.vx
        end
    end,
}
"#;

#[cfg(feature = "lua")]
const SPINNER_SCRIPT: &str = r#"
return {
    spawn = function(a)
        a.vars.charge = 1.5
        a.vars.flag = false
    end,
    tick = function(a)
        a.vars.charge = (a.vars.charge or 0) + 0.25
        a.vars.flag = not a.vars.flag
    end,
}
"#;

impl MultiRoomGame {
    fn init(ctx: &mut Ctx) -> Self {
        let reverse = REVERSE_SHEETS.load(Ordering::Relaxed);
        if reverse {
            ctx.assets.add_sheet("bot", make_sheet(2, 90));
            ctx.assets.add_sheet("hero", make_sheet(3, 110));
        } else {
            ctx.assets.add_sheet("hero", make_sheet(3, 110));
            ctx.assets.add_sheet("bot", make_sheet(2, 90));
        }

        let hero_sheet = ctx.assets.find("hero").unwrap();
        let bot_sheet = ctx.assets.find("bot").unwrap();

        #[cfg(feature = "lua")]
        {
            ctx.scripts.load_source("walker", WALKER_SCRIPT).unwrap();
            ctx.scripts.load_source("spinner", SPINNER_SCRIPT).unwrap();
        }

        // Visual / gameplay settings
        ctx.gfx.settings.lighting = true;
        ctx.gfx.settings.ambient = Color::linear(0.06, 0.08, 0.12);
        ctx.gfx.settings.sky_top = Color::linear(0.10, 0.18, 0.35);
        ctx.gfx.settings.sky_bottom = Color::linear(0.25, 0.32, 0.42);
        ctx.gfx.settings.wind = Vec2::new(1.25, -0.15);

        // Destructible terrain: rock floor, wood shelf, sand mound, water basin, back wall,
        // plus a custom material and custom reaction.
        let custom_mat;
        {
            let t = ctx.world.create_terrain(128, 72, Vec2::ZERO, 10);
            t.generate_materials(|x, y| {
                if y >= 54 {
                    Some(([95, 92, 100, 255], Material::Rock))
                } else if y >= 48 && (16..56).contains(&x) {
                    Some(([138, 92, 48, 255], Material::Wood))
                } else if y >= 46 && (72..108).contains(&x) {
                    Some(([64, 130, 210, 200], Material::Water))
                } else if y >= 38 && y < 48 && (24..44).contains(&x) {
                    Some(([210, 185, 110, 255], Material::Sand))
                } else {
                    None
                }
            });
            t.generate_back(|x, y| (y >= 24 && (10..118).contains(&x)).then_some([48, 44, 56]));
            custom_mat = t
                .define_material(MaterialDef::new("ember_dust", Phase::Powder, 110))
                .expect("define custom material");
            assert!(t.add_reaction(Reaction {
                a: custom_mat,
                b: Material::Water,
                chance: 0.5,
                a_becomes: Some(Material::Steam),
                b_becomes: None,
            }));
            t.heat_circle(Vec2::new(30.0, 50.0), 6.0, 220);
            t.discharge(Vec2::new(88.0, 50.0), 200);
        }

        // Two-layer tilemap: solid blocks + decorative overlay
        let block = encode_cell(Some(Sprite::WHITE), 0, true);
        let decor = encode_cell(Some(Sprite::WHITE), 0, false);
        let mut solid_cells = vec![0u32; 16 * 9];
        let mut decor_cells = vec![0u32; 16 * 9];
        for tx in 0..16 {
            if tx % 3 == 0 {
                solid_cells[2 * 16 + tx] = block;
            }
            if tx % 4 == 1 {
                decor_cells[1 * 16 + tx] = decor;
            }
        }
        ctx.world.add_tilemap(
            Vec2::ZERO,
            (16, 9),
            (8, 8),
            vec![
                LayerDesc { name: "blocks".into(), layer: 12, cells: solid_cells, ..Default::default() },
                LayerDesc { name: "decor".into(), layer: 14, cells: decor_cells, opacity: 0.75, ..Default::default() },
            ],
            Vec::new(),
        );

        // Weather + day clock + time bubble + placed light
        ctx.weather.set_climate(Climate::stormy());
        ctx.weather.set_day(0.28, 3600);
        ctx.weather.set_focus(Vec2::new(64.0, 36.0));
        ctx.time.bubble(1, BubbleShape::circle(Vec2::new(40.0, 40.0), 18.0), 0.5);
        ctx.time.bubble_visual(1, BubbleVisual { rim: Some(Color::linear(0.2, 0.4, 0.9)), feather: 2.0, ..Default::default() });

        let torch_light = ctx.lights.place(
            Light::point(Vec2::new(64.0, 36.0), 48.0).color(Color::hex(0xffcc88)).intensity(1.4),
        );

        // Input history for echoes
        ctx.input.keep_history(64);
        ctx.input.bind("right", [Key::Right]);

        // Tags & actors
        let hero_tag = ctx.actors.tag("hero");
        let bot_tag = ctx.actors.tag("bot");

        let hero_actor = Actor {
            sheet: Some(hero_sheet),
            anim: ctx.assets.sheet(hero_sheet).all(),
            tags: hero_tag,
            light_radius: 24.0,
            light_color: Color::hex(0xffe0a0),
            light_intensity: 1.2,
            hearing: 1.0,
            flammability: 0.8,
            ignores_liquid: true,
            ..Actor::at(Vec2::new(28.0, 20.0))
        };
        let hero = ctx.actors.spawn(hero_actor);

        let mut bots = Vec::new();
        for i in 0..3 {
            let a = Actor {
                sheet: Some(bot_sheet),
                anim: ctx.assets.sheet(bot_sheet).all(),
                tags: bot_tag,
                vel: Vec2::new(if i % 2 == 0 { 0.5 } else { -0.5 }, 0.0),
                hearing: 1.5,
                flammability: 0.9,
                ignores_liquid: true,
                ..Actor::at(Vec2::new(22.0 + i as f32 * 30.0, 18.0))
            };
            #[cfg(feature = "lua")]
            let id = ctx.spawn_scripted(if i % 2 == 0 { "walker" } else { "spinner" }, a);
            #[cfg(not(feature = "lua"))]
            let id = ctx.actors.spawn(a);
            if let Some(id) = id {
                bots.push(id);
            }
        }

        // Echo actor driven by a deterministic InputTrack
        let echo_actor = ctx.sim.actors.spawn(Actor {
            sheet: Some(bot_sheet),
            anim: ctx.assets.sheet(bot_sheet).all(),
            tags: bot_tag,
            ignores_liquid: true,
            ..Actor::at(Vec2::new(96.0, 24.0))
        });
        if let Some(eid) = echo_actor {
            let frames = vec![InputFrame::default(); 16];
            ctx.actors.set_input(eid, InputTrack::new(&frames));
        }

        MultiRoomGame {
            room: 1,
            score: 100,
            dug_pixels: 0,
            hero,
            bots,
            echo_actor,
            torch_light,
            custom_mat,
            reject_version: None,
        }
    }
}

impl Game for MultiRoomGame {

    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        self.score = self.score.wrapping_add(1);

        // Move hero & hop deterministically
        if let Some(hid) = self.hero {
            let hop = ctx.rng.chance(0.06);
            let dx = ctx.rng.range(-1.1, 1.1);
            let dy = -ctx.rng.range(1.2, 2.4);
            if let Some(a) = ctx.actors.get_mut(hid) {
                if a.on_ground && hop {
                    a.vel = Vec2::new(dx, dy);
                } else if a.on_ground {
                    a.vel.x *= 0.85;
                }
            }
        }

        // Periodic terrain edits, custom material, explosions, and fire
        if tick % 45 == 10 {
            let x = ctx.rng.range(16.0, 112.0);
            let y = ctx.rng.range(48.0, 62.0);
            let mut removed = 0u32;
            if let Some(t) = ctx.world.terrain.as_mut() {
                t.carve_circle(Vec2::new(x, y), 3.5, |_| removed += 1);
                t.scorch_circle(Vec2::new(x, y), 5.0, 0.35);
            }
            self.dug_pixels += removed;
            ctx.fx.shockwave(Vec2::new(x, y), 18.0, 2.5, 14);
            ctx.noise(Vec2::new(x, y), 1.4);
        }

        if tick % 90 == 25 {
            let x = ctx.rng.range(20.0, 100.0);
            if let Some(t) = ctx.world.terrain.as_mut() {
                t.paint_material(Vec2::new(x, 34.0), 2.5, [240, 130, 60, 255], self.custom_mat);
                t.explode(Vec2::new(x, 54.0), 3.0, 200, |_| {});
            }
            ctx.fx.flash(Vec2::new(x, 50.0), 28.0, Color::hex(0xffaa44), 1.5, 10);
            ctx.fx.shake(2.0, 8);
        }

        // Periodic tilemap edits & layer opacity tweak
        if tick % 55 == 12 {
            let tx = ctx.rng.below(16) as i32;
            let map = &mut ctx.world.tilemaps[0];
            let next = if map.cell(0, tx, 2) == 0 { encode_cell(Some(Sprite::WHITE), 0, true) } else { 0 };
            map.set_cell(0, tx, 2, next);
            map.layers[1].opacity = if (tick / 55) % 2 == 0 { 0.65 } else { 0.85 };
        }

        // Periodic broadcast, burst fx, script prim, and room transition flag
        if tick % 70 == 30 {
            let ping = ctx.actors.hook("ping");
            ctx.actors.broadcast(ping, &[HookArg::Number(tick as f64)]);
            ctx.fx.push_prim(ScriptPrim {
                kind: ScriptPrimKind::Circle,
                a: Vec2::new(64.0, 32.0),
                b: Vec2::new(5.0, 0.0),
                width: 1.0,
                color: Color::hex(0x66ccff),
                layer: 20,
                emissive: 0.0,
                gloss: 0.0,
                opacity: 1.0,
                unlit: false,
                casts_shadow: false,
                age: 0,
                duration: 12,
            });
            let burst = BurstFx::new(Vec2::new(64.0, 32.0), Burst::new(Vec2::new(64.0, 32.0), 4))
                .every_ticks(4)
                .duration(16)
                .seed(tick as u32);
            ctx.fx.spawn(burst);
        }

        if tick == 400 {
            self.room = 2;
            ctx.fx.transition(Transition::fade(20));
            if let Some(&b0) = self.bots.first() {
                ctx.actors.ignite(b0, 120);
            }
        }
        if tick == 1200 {
            self.room = 3;
            ctx.time.hitstop(2);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(64.0, 36.0));
    }

    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        let payload = FullPayload {
            room: self.room,
            score: self.score,
            dug_pixels: self.dug_pixels,
            hero: self.hero.map(ActorId::to_number),
            bots: self.bots.iter().map(|id| id.to_number()).collect(),
            echo_actor: self.echo_actor.map(ActorId::to_number),
            torch_light: self.torch_light.map(LightId::to_number),
        };
        Ok(Some(to_json(&payload)?))
    }

    fn load_state(&mut self, game_version: &str, bytes: &[u8]) -> Result<(), String> {
        if let Some(bad) = &self.reject_version
            && game_version == bad
        {
            return Err(format!("incompatible game save version '{game_version}'"));
        }
        let payload: FullPayload = from_json(bytes)?;
        self.room = payload.room;
        self.score = payload.score;
        self.dug_pixels = payload.dug_pixels;
        self.hero = payload.hero.map(ActorId::from_number);
        self.bots = payload.bots.into_iter().map(ActorId::from_number).collect();
        self.echo_actor = payload.echo_actor.map(ActorId::from_number);
        self.torch_light = payload.torch_light.map(LightId::from_number);
        Ok(())
    }
}

fn make_game(seed: u64, save_version: &str, reverse_sheets: bool) -> HeadlessGame<MultiRoomGame> {
    REVERSE_SHEETS.store(reverse_sheets, Ordering::Relaxed);
    let mut cfg = Config::new("world-save-test");
    cfg.seed = seed;
    cfg.save_version = save_version.into();
    cfg.gfx = GfxConfig { virtual_size: (128, 72), guard: 8, max_sprites: 128, max_particles: 1024, ..Default::default() };
    HeadlessGame::new(&cfg, 1, MultiRoomGame::init).unwrap()
}

fn combined_hash(h: &HeadlessGame<MultiRoomGame>) -> u64 {
    let mut hasher = StateHash::new();
    let g = &h.engine.game;
    hasher.write_pod(&[h.engine.state_hash(), g.room as u64, g.score, g.dug_pixels as u64]);
    hasher.write_pod(&g.hero.map_or(0.0, ActorId::to_number));
    for id in &g.bots {
        hasher.write_pod(&id.to_number());
    }
    hasher.write_pod(&g.echo_actor.map_or(0.0, ActorId::to_number));
    hasher.write_pod(&g.torch_light.map_or(0.0, LightId::to_number));
    hasher.finish()
}

#[test]
fn multi_room_long_run_save_restore_matches_600_ticks() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut orig = make_game(42, "multi-room-v1", false);

    // Run a long multi-room session (2400 ticks across rooms 1 -> 2 -> 3).
    for _ in 0..2400 {
        orig.engine.tick();
    }
    assert_eq!(orig.engine.game.room, 3);

    let save = orig.engine.save_world_cpu().expect("save_world_cpu must succeed");
    assert_eq!(save.format_version, SAVE_FORMAT_VERSION);
    assert_eq!(save.tick(), orig.engine.sim.time.tick);
    assert_eq!(save.played(), orig.engine.sim.time.played());
    assert_eq!(save.game_version(), "multi-room-v1");
    assert!(!save.has_gpu());
    assert!(save.approx_bytes() > 0);
    assert!(save.game_state.is_some());

    // Restore into a completely fresh engine instance (started with a different RNG seed).
    let mut restored = make_game(9999, "multi-room-v1", false);
    restored.engine.load_world(&save).expect("load_world into fresh engine must succeed");

    assert_eq!(restored.engine.state_hash(), orig.engine.state_hash(), "state_hash matches immediately after load_world");
    assert_eq!(restored.engine.game, orig.engine.game, "game state matches immediately after load_world");

    // Step both engines for 600 subsequent ticks and verify bit-exact parity on every single tick.
    for step in 1..=600 {
        orig.engine.tick();
        restored.engine.tick();
        assert_eq!(
            restored.engine.state_hash(),
            orig.engine.state_hash(),
            "engine state_hash diverged at post-load tick +{step}"
        );
        assert_eq!(
            combined_hash(&restored),
            combined_hash(&orig),
            "combined game+engine hash diverged at post-load tick +{step}"
        );
    }

    // Verify rendering succeeds cleanly on the restored engine (terrain & tilemap GPU reupload).
    restored.render();

    // Also verify name-based sheet resolution when a target engine registers sheets in reverse order.
    let mut reversed = make_game(7, "multi-room-v1", true);
    reversed.engine.load_world(&save).expect("load_world with reversed sheet registration order");
    let expected_hero_sheet = reversed.engine.assets.find("hero").unwrap();
    let expected_bot_sheet = reversed.engine.assets.find("bot").unwrap();
    assert_ne!(expected_hero_sheet, orig.engine.assets.find("hero").unwrap(), "sheet IDs differ between sessions");
    let hero_id = reversed.engine.game.hero.unwrap();
    assert_eq!(reversed.engine.sim.actors.get(hero_id).unwrap().sheet, Some(expected_hero_sheet));
    for &bid in &reversed.engine.game.bots {
        assert_eq!(reversed.engine.sim.actors.get(bid).unwrap().sheet, Some(expected_bot_sheet));
    }
}

#[test]
fn room1_save_mutate_and_reload_restores_exact_state() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut live = make_game(77, "room1-v1", false);
    let mut reference = make_game(77, "room1-v1", false);

    // Play room 1 for 220 ticks on both engines.
    for _ in 0..220 {
        live.engine.tick();
        reference.engine.tick();
    }
    assert_eq!(live.engine.game.room, 1);

    // Save room 1.
    let room1_save = live.engine.save_world_cpu().expect("save room 1");
    let room1_hash = live.engine.state_hash();
    let room1_game = live.engine.game.clone();
    let room1_pixel = live.engine.world.terrain.as_ref().unwrap().pixel(30, 55);
    let room1_back = live.engine.world.terrain.as_ref().unwrap().back_pixel(30, 55);
    let room1_mat = live.engine.world.terrain.as_ref().unwrap().material_at(30, 55);
    let room1_cell = live.engine.world.tilemaps[0].cell(0, 3, 2);
    let room1_sky = live.engine.world.sky_y(30.0);
    let room1_walk_solid = live.engine.world.solid_box(Vec2::new(29.0, 55.0), Vec2::new(31.0, 57.0));

    // Heavily mutate live engine: dig, burn, flood, edit tiles, despawn actors, advance 300 ticks.
    {
        let t = live.engine.world.terrain.as_mut().unwrap();
        t.carve_circle(Vec2::new(30.0, 55.0), 14.0, |_| {});
        t.paint_material(Vec2::new(60.0, 30.0), 12.0, [50, 120, 240, 220], Material::Water);
        t.ignite_circle(Vec2::new(36.0, 50.0), 10.0);
    }
    {
        let map = &mut live.engine.world.tilemaps[0];
        for tx in 0..16 {
            map.set_cell(0, tx, 2, 0);
        }
        map.layers[1].visible = false;
        map.layers[1].opacity = 0.1;
    }
    if let Some(&b0) = live.engine.game.bots.first() {
        live.engine.sim.actors.ignite(b0, 120);
        live.engine.sim.actors.despawn(b0);
    }
    live.engine.renderer.settings.wind = Vec2::new(-8.0, 3.0);
    for _ in 0..300 {
        live.engine.tick();
    }
    assert_ne!(live.engine.state_hash(), room1_hash, "mutations must diverge state_hash");
    assert_ne!(live.engine.world.terrain.as_ref().unwrap().pixel(30, 55), room1_pixel);

    // Reload room 1 save into the SAME live engine.
    live.engine.load_world(&room1_save).expect("reload room 1 into same engine");

    assert_eq!(live.engine.state_hash(), room1_hash, "state_hash restored to room 1");
    assert_eq!(live.engine.game, room1_game, "game state restored to room 1");
    assert_eq!(live.engine.world.terrain.as_ref().unwrap().pixel(30, 55), room1_pixel);
    assert_eq!(live.engine.world.terrain.as_ref().unwrap().back_pixel(30, 55), room1_back);
    assert_eq!(live.engine.world.terrain.as_ref().unwrap().material_at(30, 55), room1_mat);
    assert_eq!(live.engine.world.tilemaps[0].cell(0, 3, 2), room1_cell);
    assert!(live.engine.world.tilemaps[0].layers[1].visible);
    assert_eq!(live.engine.world.sky_y(30.0), room1_sky);
    assert_eq!(live.engine.world.solid_box(Vec2::new(29.0, 55.0), Vec2::new(31.0, 57.0)), room1_walk_solid);

    // Step reloaded live engine alongside untouched reference engine for 300 ticks.
    for step in 1..=300 {
        live.engine.tick();
        reference.engine.tick();
        assert_eq!(
            live.engine.state_hash(),
            reference.engine.state_hash(),
            "reloaded engine diverged from untouched reference at +{step}"
        );
        assert_eq!(live.engine.game, reference.engine.game, "game diverged at +{step}");
    }
}

#[test]
fn load_world_preserves_local_display_and_debug_settings() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut src = make_game(11, "settings-v1", false);
    {
        let s = &mut src.engine.renderer.settings;
        // Gameplay & visual settings that MUST be saved and restored:
        s.lighting = true;
        s.ambient = Color::linear(0.11, 0.22, 0.33);
        s.ambient_bottom = Some(Color::linear(0.04, 0.05, 0.06));
        s.sky_top = Color::linear(0.15, 0.25, 0.45);
        s.sky_bottom = Color::linear(0.35, 0.40, 0.50);
        s.emissive_scale = 1.75;
        s.light_bands = 6.0;
        s.penetration = 3.5;
        s.dither = 0.6;
        s.dither_bias = 0.25;
        s.dither_hold = 0.03;
        s.dither_pattern = DitherPattern::Bayer8;
        s.dither_anchor = DitherAnchor::World;
        s.bloom = 0.45;
        s.bloom_threshold = 0.85;
        s.ao_strength = 0.65;
        s.rim_strength = 0.4;
        s.clean_rotation = true;
        s.wind = Vec2::new(3.5, -0.75);
        s.gust = 0.8;
        s.fog.enabled = true;
        s.fog.explored_desaturate = 0.85;
        s.gi = Gi::RadianceCascades { cascades: 4, interval: 1.5, strength: 1.2, bounce: 0.4 };
        s.feedback.decay = 0.92;
        s.feedback.zoom = 1.02;
        s.volumetrics.enabled = true;
        s.volumetrics.density = 0.7;
        s.screen_filters.crt_scanlines = 0.25;
        s.screen_filters.vignette = 0.3;
        s.cycles.push(Cycle { ramp: 0, speed: 6.0, reverse: true, blend: true });

        // Local display & debug preferences that MUST NOT overwrite target engine:
        s.scaling = Scaling::Integer;
        s.show_stats = true;
        s.gpu_timings = true;
        s.buffer_view = BufferView::Light;
    }

    let save = src.engine.save_world().expect("save_world");

    let mut dst = make_game(22, "settings-v1", false);
    {
        let s = &mut dst.engine.renderer.settings;
        // Distinct gameplay/visual settings to confirm they get overwritten:
        s.lighting = false;
        s.ambient = Color::linear(0.9, 0.9, 0.9);
        s.ambient_bottom = None;
        s.emissive_scale = 0.5;
        s.ao_strength = 0.0;
        s.rim_strength = 0.0;
        s.clean_rotation = false;
        s.dither_pattern = DitherPattern::Bayer2;
        s.dither_anchor = DitherAnchor::Screen;
        s.wind = Vec2::ZERO;
        s.fog.enabled = false;
        s.gi = Gi::Off;
        s.feedback.decay = 0.0;
        s.volumetrics.enabled = false;
        s.screen_filters.crt_scanlines = 0.0;
        s.cycles.clear();

        // Distinct local display & debug prefs that MUST survive load_world:
        s.scaling = Scaling::Stretch;
        s.show_stats = false;
        s.gpu_timings = false;
        s.buffer_view = BufferView::Albedo;
    }

    dst.engine.load_world(&save).expect("load_world");

    let s = &dst.engine.renderer.settings;
    // Gameplay & visual settings restored from save:
    assert!(s.lighting);
    assert_eq!(s.ambient, Color::linear(0.11, 0.22, 0.33));
    assert_eq!(s.ambient_bottom, Some(Color::linear(0.04, 0.05, 0.06)));
    assert_eq!(s.sky_top, Color::linear(0.15, 0.25, 0.45));
    assert_eq!(s.sky_bottom, Color::linear(0.35, 0.40, 0.50));
    assert_eq!(s.emissive_scale, 1.75);
    assert_eq!(s.light_bands, 6.0);
    assert_eq!(s.penetration, 3.5);
    assert_eq!(s.dither, 0.6);
    assert_eq!(s.dither_bias, 0.25);
    assert_eq!(s.dither_hold, 0.03);
    assert_eq!(s.dither_pattern, DitherPattern::Bayer8);
    assert_eq!(s.dither_anchor, DitherAnchor::World);
    assert_eq!(s.bloom, 0.45);
    assert_eq!(s.bloom_threshold, 0.85);
    assert_eq!(s.ao_strength, 0.65);
    assert_eq!(s.rim_strength, 0.4);
    assert!(s.clean_rotation);
    assert_eq!(s.wind, Vec2::new(3.5, -0.75));
    assert_eq!(s.gust, 0.8);
    assert!(s.fog.enabled);
    assert_eq!(s.fog.explored_desaturate, 0.85);
    assert_eq!(s.gi, Gi::RadianceCascades { cascades: 4, interval: 1.5, strength: 1.2, bounce: 0.4 });
    assert_eq!(s.feedback.decay, 0.92);
    assert_eq!(s.feedback.zoom, 1.02);
    assert!(s.volumetrics.enabled);
    assert_eq!(s.volumetrics.density, 0.7);
    assert_eq!(s.screen_filters.crt_scanlines, 0.25);
    assert_eq!(s.screen_filters.vignette, 0.3);
    assert_eq!(s.cycles.len(), 1);
    assert_eq!(s.cycles[0].ramp, 0);
    assert_eq!(s.cycles[0].speed, 6.0);
    assert!(s.cycles[0].reverse);
    assert!(s.cycles[0].blend);

    // Local display & debug preferences preserved from target engine:
    assert_eq!(s.scaling, Scaling::Stretch);
    assert!(!s.show_stats);
    assert!(!s.gpu_timings);
    assert_eq!(s.buffer_view, BufferView::Albedo);
}

#[test]
fn load_world_refuses_invalid_saves_atomically() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut game = make_game(55, "atomic-v1", false);
    for _ in 0..80 {
        game.engine.tick();
    }
    let valid_save = game.engine.save_world_cpu().expect("capture valid save");

    // Advance so live state is clearly distinct from `valid_save`.
    for _ in 0..60 {
        game.engine.tick();
    }
    let before_hash = game.engine.state_hash();
    let before_game = game.engine.game.clone();
    assert_ne!(game.engine.sim.time.tick, valid_save.tick());

    let assert_refused = |game: &mut HeadlessGame<MultiRoomGame>, bad: &WorldSave, label: &str| {
        let res = game.engine.load_world(bad);
        assert!(res.is_err(), "{label}: expected Err, got Ok");
        assert_eq!(game.engine.state_hash(), before_hash, "{label}: live engine state_hash mutated on failure (violates R10)");
        assert_eq!(game.engine.game, before_game, "{label}: live game state mutated on failure (violates R10)");
    };

    // 1. Unsupported format_version
    {
        let mut bad = valid_save.clone();
        bad.format_version = SAVE_FORMAT_VERSION + 1;
        assert_refused(&mut game, &bad, "wrong format_version");
    }

    // 2. Missing sprite sheet name
    {
        let mut bad = valid_save.clone();
        let slot = bad.cpu.actors.slots.iter_mut().find_map(|(_, a)| a.as_mut()).expect("live actor");
        slot.sheet = Some("nonexistent_sheet".into());
        assert_refused(&mut game, &bad, "missing actor sprite sheet");
    }

    // 3. Missing Lua behaviour name
    #[cfg(feature = "lua")]
    {
        let mut bad = valid_save.clone();
        let scripts = bad.cpu.scripts.as_mut().expect("scripts save present");
        let first = scripts.actors.first_mut().expect("scripted actor present");
        first.behaviour = "no_such_behaviour".into();
        assert_refused(&mut game, &bad, "missing Lua behaviour");
    }

    // 4. Tilemap index out of range, mismatched dimensions, mismatched layer count
    {
        let mut bad = valid_save.clone();
        bad.cpu.world.tilemaps[0].index = 99;
        assert_refused(&mut game, &bad, "out-of-range tilemap index");
    }
    {
        let mut bad = valid_save.clone();
        bad.cpu.world.tilemaps[0].size = (32, 32);
        assert_refused(&mut game, &bad, "mismatched tilemap dimensions");
    }
    {
        let mut bad = valid_save.clone();
        bad.cpu.world.tilemaps[0].layers.pop();
        assert_refused(&mut game, &bad, "mismatched tilemap layer count");
    }

    // 5. Truncated terrain pixel buffer, material buffer, back buffer, and corrupt field chunk
    {
        let mut bad = valid_save.clone();
        bad.cpu.world.terrain.as_mut().unwrap().pixels.truncate(16);
        assert_refused(&mut game, &bad, "truncated terrain pixels");
    }
    {
        let mut bad = valid_save.clone();
        bad.cpu.world.terrain.as_mut().unwrap().materials.truncate(16);
        assert_refused(&mut game, &bad, "truncated terrain materials");
    }
    {
        let mut bad = valid_save.clone();
        bad.cpu.world.terrain.as_mut().unwrap().back_pixels.as_mut().unwrap().truncate(16);
        assert_refused(&mut game, &bad, "truncated terrain back_pixels");
    }
    {
        let mut bad = valid_save.clone();
        let terrain = bad.cpu.world.terrain.as_mut().unwrap();
        terrain.field_chunks.push(voidlith::save::FieldChunkSave { region: 0, bytes: vec![0u8; 10] });
        assert_refused(&mut game, &bad, "bad terrain field chunk length");
    }
    {
        let mut bad = valid_save.clone();
        let terrain = bad.cpu.world.terrain.as_mut().unwrap();
        terrain.field_chunks.push(voidlith::save::FieldChunkSave { region: 999_999, bytes: vec![0u8; 768] });
        assert_refused(&mut game, &bad, "out-of-range terrain field region");
    }

    // 6. Failing Game::load_state (version refusal & corrupt JSON bytes)
    {
        let mut bad = valid_save.clone();
        bad.game_state = Some(b"{ not valid json".to_vec());
        assert_refused(&mut game, &bad, "corrupt game_state JSON");
    }
    {
        game.engine.game.reject_version = Some("atomic-v1".into());
        let expected_game = game.engine.game.clone();
        let res = game.engine.load_world(&valid_save);
        assert!(res.is_err(), "game version rejection must return Err");
        assert_eq!(game.engine.state_hash(), before_hash, "engine untouched when Game::load_state fails");
        assert_eq!(game.engine.game, expected_game, "game untouched when Game::load_state fails");
        game.engine.game.reject_version = None;
    }

    // 7. Malformed weather state, input history capacity/bounds, tick overflow, non-finite flying pixel, waiting blasts
    {
        let mut bad = valid_save.clone();
        bad.cpu.weather.core.state = 99;
        assert_refused(&mut game, &bad, "out-of-range weather state");
    }
    {
        let mut bad = valid_save.clone();
        bad.cpu.weather.core.climate.states[0].min_ticks = 500;
        bad.cpu.weather.core.climate.states[0].max_ticks = 100;
        assert_refused(&mut game, &bad, "weather min_ticks > max_ticks");
    }
    {
        let mut bad = valid_save.clone();
        bad.cpu.time.tick = u64::MAX / 2;
        assert_refused(&mut game, &bad, "overflowing time tick");
    }
    {
        let mut bad = valid_save.clone();
        bad.cpu.world.terrain.as_mut().unwrap().flying.push(voidlith::save::FlyingSave {
            pos: [f32::NAN, 10.0],
            vel: [0.0, 0.0],
            material: 1,
            rgba: [255, 255, 255, 255],
        });
        assert_refused(&mut game, &bad, "non-finite flying terrain pixel");
    }
    {
        let mut bad = valid_save.clone();
        let blast = voidlith::save::WaitingBlastSave { pos: [20.0, 20.0], radius: 4.0 };
        bad.cpu.world.terrain.as_mut().unwrap().meta.waiting_blasts = vec![blast; voidlith::world::thrown::MAX_BLASTS + 1];
        assert_refused(&mut game, &bad, "more waiting blasts than MAX_BLASTS");
    }
    for (pos, radius, what) in [([f32::NAN, 20.0], 4.0, "a NaN waiting blast position"), ([20.0, f32::INFINITY], 4.0, "an infinite waiting blast position"), ([20.0, 20.0], f32::NAN, "a NaN waiting blast radius"), ([20.0, 20.0], f32::INFINITY, "an infinite waiting blast radius")] {
        let mut bad = valid_save.clone();
        bad.cpu.world.terrain.as_mut().unwrap().meta.waiting_blasts.push(voidlith::save::WaitingBlastSave { pos, radius });
        assert_refused(&mut game, &bad, what);
    }
    {
        let mut bad = valid_save.clone();
        bad.cpu.input_history = Some(voidlith::save::InputHistorySave {
            capacity: 1_000_000_000,
            oldest: 0,
            next: 0,
            frames: Vec::new(),
        });
        assert_refused(&mut game, &bad, "huge input_history capacity");
    }
    {
        let mut bad = valid_save.clone();
        bad.cpu.input_history = Some(voidlith::save::InputHistorySave {
            capacity: 16,
            oldest: 50,
            next: 10,
            frames: Vec::new(),
        });
        assert_refused(&mut game, &bad, "input_history oldest > next");
    }

    // Finally confirm the unmodified valid_save still loads cleanly!
    game.engine.load_world(&valid_save).expect("valid_save loads cleanly after all refusals");
    assert_eq!(game.engine.sim.time.tick, valid_save.tick());
}

/// Sprites made before the map is loaded: a game that made other sprites first gets
/// other sprite ids for the same map's tiles.
static PADDING_SPRITES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(Clone)]
struct MapGame;

impl MapGame {
    fn init(ctx: &mut Ctx) -> Self {
        for _ in 0..PADDING_SPRITES.load(Ordering::SeqCst) {
            ctx.gfx.sprite_from_rgba(1, 1, &[255, 0, 0, 255], (0, 0));
        }
        ctx.assets.load_tiled(ctx.gfx, &mut ctx.sim.world, "assets/level.tmj", Vec2::ZERO, 10).unwrap();
        MapGame
    }
}

impl Game for MapGame {
    fn update(&mut self, _ctx: &mut Ctx) {}
    fn draw(&self, _frame: &mut Frame) {}
    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
}

fn map_game(padding: usize) -> HeadlessGame<MapGame> {
    PADDING_SPRITES.store(padding, Ordering::SeqCst);
    let mut cfg = Config::new("map save");
    cfg.gfx.virtual_size = (64, 64);
    HeadlessGame::new(&cfg, 1, MapGame::init).unwrap()
}

fn all_cells(h: &HeadlessGame<MapGame>) -> Vec<u32> {
    let map = &h.engine.world.tilemaps[0];
    let (w, hgt) = map.size;
    (0..map.layers.len()).flat_map(|l| (0..hgt as i32).flat_map(move |y| (0..w as i32).map(move |x| (l, x, y)))).map(|(l, x, y)| map.cell(l, x, y)).collect()
}

fn from_err(r: Result<(), String>) -> String {
    r.expect_err("the load should be refused")
}

fn differing(a: &[u32], b: &[u32]) -> usize {
    a.iter().zip(b).filter(|(x, y)| x != y).count() + a.len().abs_diff(b.len())
}

#[test]
fn a_save_of_a_tiled_map_loads_into_a_game_whose_sprites_were_made_in_another_order() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // The game saved made five sprites before the map; the game loaded made none, so its
    // tiles are other sprites. After the load, each cell shows the same tile as before.
    let mut saved = map_game(5);
    saved.step();
    let mut loaded = map_game(0);
    loaded.step();
    let own = all_cells(&loaded);
    assert_ne!(all_cells(&saved), own, "the two games' cells should name different sprites");
    let save = saved.engine.save_world().unwrap();
    loaded.engine.load_world(&save).unwrap();
    assert_eq!(differing(&all_cells(&loaded), &own), 0, "cells that show another tile after the load");
    // A save of a map with other tiles than the loaded one's is refused.
    let mut other = save.clone();
    other.cpu.world.tilemaps[0].tiles.pop();
    let why = from_err(map_game(0).engine.load_world(&other));
    assert!(why.contains("tiles of its own"), "{why}");
    // Through the file format too.
    let bytes = voidlith::save::io::encode_container(voidlith::save::io::SaveKind::WorldSave, &save, &[]).unwrap();
    let (_, decoded, _) = voidlith::save::io::decode_container(&bytes, voidlith::save::io::SaveKind::WorldSave).unwrap();
    let mut from_file = map_game(0);
    from_file.step();
    from_file.engine.load_world(&decoded).unwrap();
    assert_eq!(differing(&all_cells(&from_file), &own), 0, "cells that show another tile after a load from the file");
}

#[derive(Clone, Default)]
struct WindProbeGame;

impl Game for WindProbeGame {
    fn update(&mut self, _ctx: &mut Ctx) {}
    fn draw(&self, _frame: &mut Frame) {}
}

#[test]
fn editing_sim_wind_between_ticks_propagates_to_renderer_and_is_preserved_in_world_save() {
    let mut cfg = Config::new("wind-sim-to-gfx");
    cfg.gfx.virtual_size = (64, 64);
    let mut game = HeadlessGame::new(&cfg, 1, |_| WindProbeGame).unwrap();
    game.step();

    // Edit `engine.wind` (`sim.wind`) between ticks without touching `renderer.settings.wind`.
    let edited = Vec2::new(2.75, -0.5);
    game.engine.wind = edited;
    assert_ne!(game.engine.renderer.settings.wind, edited);

    // Immediate between-tick `save_world` captures the edited `engine.wind` even before ticking.
    let save_before_tick = game.engine.save_world().unwrap();
    assert_eq!(save_before_tick.cpu.wind, edited.to_array());
    assert_eq!(save_before_tick.cpu.settings.wind, edited.to_array());

    // Restoring that save into a fresh engine preserves the wind on both sides.
    let mut restored = HeadlessGame::new(&cfg, 1, |_| WindProbeGame).unwrap();
    restored.engine.load_world(&save_before_tick).unwrap();
    assert_eq!(restored.engine.wind, edited);
    assert_eq!(restored.engine.renderer.settings.wind, edited);

    // Ticking propagates `engine.wind` into `engine.renderer.settings.wind`.
    game.engine.tick();
    assert_eq!(game.engine.wind, edited);
    assert_eq!(game.engine.renderer.settings.wind, edited);
    let save_after_tick = game.engine.save_world().unwrap();
    assert_eq!(save_after_tick.cpu.wind, edited.to_array());
    assert_eq!(save_after_tick.cpu.settings.wind, edited.to_array());
}

#[test]
fn editing_renderer_settings_wind_between_ticks_is_immediately_reflected_in_snapshot_and_state_hash() {
    let mut cfg = Config::new("wind-gfx-to-sim");
    cfg.gfx.virtual_size = (64, 64);
    let mut game = HeadlessGame::new(&cfg, 1, |_| WindProbeGame).unwrap();
    game.step();

    let hash_before = game.engine.state_hash();
    let mut reused_snap = game.engine.snapshot();

    // Edit `engine.renderer.settings.wind` between ticks without touching `engine.wind`.
    let edited = Vec2::new(-1.5, 0.75);
    game.engine.renderer.settings.wind = edited;
    assert_ne!(game.engine.wind, edited);

    // `state_hash`, `snapshot`, and in-place `save` immediately reflect the edited wind.
    let hash_edited = game.engine.state_hash();
    assert_ne!(hash_edited, hash_before, "state_hash must reflect between-tick renderer.settings.wind edit");
    let snap = game.engine.snapshot();
    game.engine.save(&mut reused_snap);

    // Ticking propagates `renderer.settings.wind` into `engine.wind`.
    game.engine.tick();
    assert_eq!(game.engine.wind, edited);
    assert_eq!(game.engine.renderer.settings.wind, edited);

    // Mutate wind away and verify restoring either snapshot brings back the edited wind on both sides.
    game.engine.wind = Vec2::new(9.0, 9.0);
    game.engine.tick();
    assert_eq!(game.engine.renderer.settings.wind, Vec2::new(9.0, 9.0));

    game.engine.restore(&snap).unwrap();
    assert_eq!(game.engine.wind, edited);
    assert_eq!(game.engine.renderer.settings.wind, edited);
    assert_eq!(game.engine.state_hash(), hash_edited);

    game.engine.wind = Vec2::ZERO;
    game.engine.tick();
    game.engine.restore(&reused_snap).unwrap();
    assert_eq!(game.engine.wind, edited);
    assert_eq!(game.engine.renderer.settings.wind, edited);
    assert_eq!(game.engine.state_hash(), hash_edited);
}
