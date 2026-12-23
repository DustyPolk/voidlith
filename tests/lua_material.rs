#![cfg(feature = "lua")]

use voidlith::assets::SpriteSheet;
#[cfg(feature = "gfx-hot-reload")]
use voidlith::engine::hot_reload::POLL_INTERVAL_FRAMES;
use voidlith::headless::{HeadlessGame, HeadlessSim, skip_without_gpu};
use voidlith::prelude::*;
#[cfg(feature = "rewind")]
use voidlith::sim::Rewind;
use voidlith::sim::script_materials::MAX_SCRIPT_MATERIALS;

#[derive(Clone)]
struct Empty;

impl Empty {
    fn init(_: &mut Ctx) -> Self {
        Empty
    }
}

impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
    }
}

fn config() -> Config {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() };
    cfg
}

const TINTED: &str = "
struct Params { tint: vec4f };
fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    out.albedo = mix(out.albedo, params.tint.rgb, params.tint.a);
    return out;
}";

const PULSER: &str = "
local SHADER = [[
struct Params { tint: vec4f };
fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    out.albedo = mix(out.albedo, params.tint.rgb, params.tint.a);
    return out;
}]]
return {
    spawn = function(self)
        self.gravity = 0
        self.collides = false
        local slot = material.wgsl('pulse', SHADER)
        self.vars.slot = slot
        self.material = slot
    end,
    update = function(self)
        local k = 0.5 + 0.5 * math.sin(time.tick() * 0.2)
        material.set(self.vars.slot, 0, 1, 0.1, 0.1, k)
    end,
}";

fn game_with(gpu: bool) -> HeadlessGame<Empty> {
    scaled(gpu, 1)
}

fn scaled(gpu: bool, scale: u32) -> HeadlessGame<Empty> {
    let cfg = config();
    let mut h = if gpu { HeadlessGame::new(&cfg, scale, Empty::init) } else { HeadlessGame::without_gpu(&cfg, scale, Empty::init) }.unwrap();
    h.engine.hot_reload.enabled = false;
    if gpu {
        let r = &mut h.engine.renderer;
        r.settings.lighting = false;
        r.settings.sky_top = Color::BLACK;
        r.settings.sky_bottom = Color::BLACK;
    }
    let block = h.engine.renderer.sprite_from_rows(&["WWWWWWWW"; 10], &[('W', 0xe0e0e0)], (4, 10));
    h.engine.assets.add_sheet("block", SpriteSheet { frames: vec![block], durations_ms: vec![100], size: (8, 10), ..Default::default() });
    h
}

fn game() -> HeadlessGame<Empty> {
    game_with(true)
}

fn spawn(h: &mut HeadlessGame<Empty>, behaviour: &str) -> ActorId {
    let sheet = h.engine.assets.find("block").unwrap();
    let actor = Actor { sheet: Some(sheet), anim: h.engine.assets.sheet(sheet).all(), gravity: 0.0, collides: false, ..Actor::at(Vec2::new(32.0, 26.0)) };
    h.engine.ctx().spawn_scripted(behaviour, actor).unwrap()
}

fn centre(h: &mut HeadlessGame<Empty>) -> [u8; 3] {
    h.render();
    let img = h.engine.renderer.read_final();
    let i = ((21 * img.0 + 32) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn no_script_errors(h: &mut HeadlessGame<Empty>) {
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
}

#[cfg(feature = "gfx-custom-shaders")]
#[test]
fn a_script_makes_and_animates_a_material() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game();
    h.engine.scripts.load_source("pulser", PULSER).unwrap();
    let id = spawn(&mut h, "pulser");
    h.engine.actors.set_material(id, None).unwrap();
    h.step();
    let plain = centre(&mut h);
    assert!(plain[0].abs_diff(plain[1]) < 8 && plain[0] > 150, "a grey block: {plain:?}");

    let mut greens = Vec::new();
    h.engine.actors.set_material(id, Some(0)).unwrap();
    for _ in 0..32 {
        h.step();
        greens.push(centre(&mut h)[1]);
    }
    let (lo, hi) = (*greens.iter().min().unwrap(), *greens.iter().max().unwrap());
    assert!(hi - lo >= 20, "the block's colour pulses: green {lo} to {hi}: {greens:?}");
    assert_eq!(h.engine.actors.script_materials.len(), 1);
    no_script_errors(&mut h);
    h.engine.assert_no_errors().unwrap();
    assert!(h.engine.renderer.shader_errors().is_empty());
}

#[cfg(feature = "gfx-custom-shaders")]
#[test]
fn a_bad_shader_is_reported_and_the_actor_draws_plain() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game();
    h.engine.scripts.load_source("bad", "return { spawn = function(self) self.gravity = 0; self.material = material.wgsl('broken', 'fn material( this is not wgsl') end }").unwrap();
    let id = spawn(&mut h, "bad");
    h.engine.actors.set_material(id, None).unwrap();
    h.step();
    let plain = centre(&mut h);
    h.engine.actors.set_material(id, Some(0)).unwrap();
    for _ in 0..5 {
        h.step();
    }
    assert_eq!(centre(&mut h), plain, "drawn plain");
    let errors = h.engine.renderer.shader_errors();
    assert_eq!(errors.len(), 1, "one message, not one a frame: {errors:?}");
    assert!(errors[0].contains("lua material 0 'broken'"), "{errors:?}");
    assert_eq!(h.engine.actors.material(id), Some(0));
    no_script_errors(&mut h);
}

#[test]
fn the_seventeenth_material_is_refused_with_a_reason() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game();
    h.engine.scripts.load_source(
        "many",
        &format!(
            "local SHADER = [[{TINTED}]]
            return {{ spawn = function(self)
                self.gravity = 0
                local made, why = 0, nil
                for i = 1, 17 do
                    local slot, reason = material.wgsl('m' .. i, SHADER .. string.rep(' ', i))
                    if slot then made += 1 else why = reason end
                end
                self.health = made
                self.material = 15
                error(why)
            end }}"
        ),
    )
    .unwrap();
    let id = spawn(&mut h, "many");
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(h.engine.actors.get(id).unwrap().health, MAX_SCRIPT_MATERIALS as f32);
    let errors = h.engine.scripts.take_errors();
    assert!(errors.iter().any(|e| e.contains("material 'm17' refused") && e.contains("at most 16")), "{errors:?}");
    assert!(h.engine.renderer.shader_errors().is_empty(), "the sixteen compile: {:?}", h.engine.renderer.shader_errors());
    assert_eq!(h.engine.actors.script_materials.len(), 16);
}

#[cfg(feature = "gfx-custom-shaders")]
#[test]
fn the_renderers_sixteen_materials_are_shared_with_rust() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game();
    for i in 0..15 {
        h.engine.renderer.material_wgsl(&format!("rust{i}.wgsl"), TINTED).unwrap();
    }
    h.engine.ctx().sim.actors.script_materials.wgsl("one", TINTED).unwrap();
    let b = h.engine.ctx().sim.actors.script_materials.wgsl("two", &format!("{TINTED} ")).unwrap();
    let sheet = h.engine.assets.find("block").unwrap();
    let anim = h.engine.assets.sheet(sheet).all();
    let first = h.engine.actors.spawn(Actor { sheet: Some(sheet), anim: anim.clone(), gravity: 0.0, ..Actor::at(Vec2::new(8.0, 26.0)) }).unwrap();
    h.engine.actors.set_material(first, Some(0)).unwrap();
    h.step();
    assert!(h.engine.renderer.shader_errors().is_empty(), "the sixteenth fits");
    let id = h.engine.actors.spawn(Actor { sheet: Some(sheet), anim, gravity: 0.0, ..Actor::at(Vec2::new(32.0, 26.0)) }).unwrap();
    h.engine.actors.set_material(id, Some(b)).unwrap();
    h.step();
    let plain = centre(&mut h);
    let errors = h.engine.renderer.shader_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("all 16 materials are in use") && errors[0].contains("lua material 1"), "{errors:?}");
    h.engine.actors.set_material(id, None).unwrap();
    h.step();
    assert_eq!(centre(&mut h), plain, "the one that did not fit draws plain");
}

#[cfg(feature = "gfx-custom-shaders")]
#[test]
fn a_path_loaded_in_lua_and_in_rust_is_one_material() {
    if skip_without_gpu() {
        return;
    }
    std::fs::create_dir_all("target/shots/83d").unwrap();
    let path = "target/shots/83d/shared.wgsl";
    std::fs::write(path, "fn material(in: MaterialIn) -> MaterialOut { return standard(in); }").unwrap();
    let mut h = game();
    let rust = h.engine.renderer.material(path).unwrap();
    h.engine.scripts.load_source("loader", &format!("return {{ spawn = function(self) self.gravity = 0; self.material = material.load('{path}') end }}")).unwrap();
    spawn(&mut h, "loader");
    h.step_ticks(3);
    assert_eq!(h.engine.renderer.material(path), Ok(rust));
    for i in 0..15 {
        h.engine.renderer.material_wgsl(&format!("more{i}.wgsl"), TINTED).unwrap();
    }
    assert!(h.engine.renderer.material_wgsl("one_too_many.wgsl", TINTED).is_err());
    no_script_errors(&mut h);
}

#[test]
fn the_hash_is_the_same_with_and_without_a_gpu() {
    let mut hashes = Vec::new();
    for gpu in [false, true] {
        if gpu && skip_without_gpu() {
            return;
        }
        let mut h = game_with(gpu);
        h.engine.scripts.load_source("pulser", PULSER).unwrap();
        spawn(&mut h, "pulser");
        let mut run = Vec::new();
        for _ in 0..40 {
            h.step();
            run.push(h.engine.state_hash());
        }
        no_script_errors(&mut h);
        hashes.push(run);
    }
    assert_eq!(hashes[0], hashes[1]);

    let mut plain = game_with(false);
    plain.step_ticks(40);
    assert_ne!(*hashes[0].last().unwrap(), plain.engine.state_hash(), "the material is in the hash");
}

#[test]
fn a_bare_sim_makes_the_same_materials_as_a_drawn_game() {
    let mut sim = HeadlessSim::from_config(&config());
    sim.with_scripts(|scripts, _| scripts.load_source("pulser", PULSER)).unwrap();
    let id = sim.spawn_scripted("pulser", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(32.0, 26.0)) }).unwrap();
    sim.step_ticks(40);
    let mut game = game_with(false);
    game.engine.scripts.load_source("pulser", PULSER).unwrap();
    spawn(&mut game, "pulser");
    game.step_ticks(40);
    assert_eq!(sim.sim.actors.material(id), Some(0));
    assert_eq!(sim.sim.actors.script_materials, game.engine.actors.script_materials);
}

#[cfg(feature = "rewind")]
#[test]
fn materials_rewind_with_the_world() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game();
    h.engine.scripts.load_source("pulser", PULSER).unwrap();
    spawn(&mut h, "pulser");
    let mut ring = Rewind::new(100);
    let mut first = Vec::new();
    for _ in 0..60 {
        h.engine.record(&mut ring);
        h.step();
        first.push((h.engine.state_hash(), h.engine.actors.script_materials.get(0).map(|m| m.uniform), centre(&mut h)));
    }
    assert_eq!(h.engine.rewind(&mut ring, 20), Ok(20));
    for (i, expected) in first.iter().enumerate().skip(20) {
        h.step();
        let now = (h.engine.state_hash(), h.engine.actors.script_materials.get(0).map(|m| m.uniform), centre(&mut h));
        assert_eq!(now, *expected, "tick {i}");
    }
    no_script_errors(&mut h);

    let mut h = game();
    h.engine.scripts.load_source("pulser", PULSER).unwrap();
    let before = h.engine.snapshot();
    spawn(&mut h, "pulser");
    h.step_ticks(5);
    assert_eq!(h.engine.actors.script_materials.len(), 1);
    h.engine.restore(&before).unwrap();
    assert_eq!(h.engine.actors.script_materials.len(), 0);
    spawn(&mut h, "pulser");
    h.step_ticks(5);
    assert_eq!(h.engine.actors.script_materials.len(), 1);
    assert!(h.engine.renderer.shader_errors().is_empty());
    #[cfg(feature = "gfx-custom-shaders")]
    {
        for i in 0..15 {
            h.engine.renderer.material_wgsl(&format!("more{i}.wgsl"), TINTED).unwrap();
        }
        assert!(h.engine.renderer.material_wgsl("one_too_many.wgsl", TINTED).is_err());
    }
}

#[test]
fn a_world_save_keeps_the_materials_and_the_pulse() {
    let mut a = game_with(false);
    a.engine.scripts.load_source("pulser", PULSER).unwrap();
    let id = spawn(&mut a, "pulser");
    a.step_ticks(25);
    let save = a.engine.save_world_cpu().unwrap();
    let json = serde_json::to_string(&save.cpu.actors).unwrap();
    assert!(json.contains("script_materials") && json.contains("\"material\":0"), "{json}");

    let mut b = game_with(false);
    b.engine.scripts.load_source("pulser", PULSER).unwrap();
    b.engine.load_world(&save).unwrap();
    assert_eq!(b.engine.actors.script_materials, a.engine.actors.script_materials);
    assert_eq!(b.engine.actors.material(id), Some(0));
    assert_eq!(b.engine.state_hash(), a.engine.state_hash());
    a.step_ticks(10);
    b.step_ticks(10);
    assert_eq!(b.engine.state_hash(), a.engine.state_hash(), "and they go on the same");
    no_script_errors(&mut b);
}

#[test]
fn a_game_with_no_script_material_saves_what_it_did_before() {
    let mut h = game_with(false);
    h.engine.scripts.load_source("still", "return { spawn = function(self) self.gravity = 0 end }").unwrap();
    spawn(&mut h, "still");
    h.step_ticks(3);
    let json = serde_json::to_string(&h.engine.save_world_cpu().unwrap().cpu.actors).unwrap();
    assert!(!json.contains("script_materials") && !json.contains("\"material\":"), "{json}");
}

#[test]
fn a_script_loaded_again_keeps_its_materials_and_makes_no_more() {
    let mut h = game_with(false);
    h.engine.scripts.load_source("pulser", PULSER).unwrap();
    let first = spawn(&mut h, "pulser");
    h.step_ticks(10);
    let before = h.engine.actors.script_materials.clone();
    h.engine.scripts.load_source("pulser", PULSER).unwrap();
    let second = spawn(&mut h, "pulser");
    h.step_ticks(2);
    assert_eq!(h.engine.actors.script_materials.len(), 1);
    assert_eq!((h.engine.actors.material(first), h.engine.actors.material(second)), (Some(0), Some(0)));
    assert_eq!(h.engine.actors.script_materials.get(0).unwrap().source, before.get(0).unwrap().source);
    no_script_errors(&mut h);
}

#[test]
fn set_refuses_what_does_not_fit_and_an_actor_refuses_a_slot_nothing_made() {
    let mut h = game_with(false);
    h.engine.scripts.load_source(
        "bad_calls",
        "return { spawn = function(self)
            self.gravity = 0
            local slot = material.wgsl('x', 'fn material(in: MaterialIn) -> MaterialOut { return standard(in); }')
            local tries = {
                function() material.set(slot, 62, 1, 2, 3) end,
                function() material.set(9, 0, 1) end,
                function() material.set(slot, 0, 0/0) end,
                function() self.material = 3 end,
                function() self.material = 'x' end,
            }
            local failed = 0
            for _, t in tries do
                if not pcall(t) then failed += 1 end
            end
            self.health = failed
            material.set(slot, 60, 1, 2, 3, 4)
            for i = 1, 20 do material.set(slot, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12) end
            self.material = slot
            self.material = nil
            self.material = slot
        end }",
    )
    .unwrap();
    let id = spawn(&mut h, "bad_calls");
    h.step();
    assert_eq!(h.engine.actors.get(id).unwrap().health, 5.0);
    let m = h.engine.actors.script_materials.get(0).unwrap();
    assert_eq!(&m.uniform[..13], &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 0.0]);
    assert_eq!(&m.uniform[60..], &[1.0, 2.0, 3.0, 4.0]);
    assert_eq!(h.engine.actors.material(id), Some(0));
    no_script_errors(&mut h);
}

#[cfg(not(feature = "gfx-custom-shaders"))]
#[test]
fn without_custom_shaders_a_script_runs_and_the_actor_draws_plain() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game();
    h.engine.scripts.load_source("pulser", PULSER).unwrap();
    let id = spawn(&mut h, "pulser");
    h.engine.actors.set_material(id, None).unwrap();
    h.step();
    let plain = centre(&mut h);
    assert!(plain[0] > 150, "{plain:?}");
    h.engine.actors.set_material(id, Some(0)).unwrap();
    for _ in 0..30 {
        h.step();
        assert_eq!(centre(&mut h), plain);
    }
    assert_eq!(h.engine.actors.script_materials.len(), 1);
    no_script_errors(&mut h);
    h.engine.assert_no_errors().unwrap();
    assert!(h.engine.renderer.shader_errors().is_empty());
}

#[cfg(feature = "gfx-custom-shaders")]
#[test]
fn a_crystal_pulses_in_pictures() {
    if skip_without_gpu() {
        return;
    }
    let mut h = scaled(true, 8);
    h.engine.scripts.load_file("glow_material", "assets/scripts/glow_material.luau").unwrap();
    spawn(&mut h, "glow_material");
    std::fs::create_dir_all("target/shots/83d").unwrap();
    let mut seen = Vec::new();
    for (n, tick) in [20u32, 35, 50].into_iter().enumerate() {
        while h.engine.time.tick < tick as u64 {
            h.step();
        }
        let c = centre(&mut h);
        h.save_output(format!("target/shots/83d/pulse_{n}.png")).unwrap();
        seen.push(c);
    }
    let spread = |ch: usize| seen.iter().map(|c| c[ch]).max().unwrap() - seen.iter().map(|c| c[ch]).min().unwrap();
    assert!((0..3).any(|ch| spread(ch) >= 20), "the mean colour moves between the three ticks: {seen:?}");
    no_script_errors(&mut h);
    h.engine.assert_no_errors().unwrap();
}

/// What a frame pays for the actors' materials as `Engine::render` runs it: the slots in use,
/// their renderer materials and `Frame::draw_actors`, timed on the wall clock with a whole
/// engine frame between, so the pool is as cold as a game leaves it.
#[cfg(feature = "gfx-custom-shaders")]
#[test]
#[ignore = "a measurement, printed"]
fn draw_actors_with_a_material_against_without() {
    if skip_without_gpu() {
        return;
    }
    let mut cfg = config();
    cfg.max_actors = 2048;
    cfg.gfx = GfxConfig { virtual_size: (320, 180), guard: 8, max_sprites: 4096, max_particles: 64, max_material_sprites: 4096, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    let block = h.engine.renderer.sprite_from_rows(&["WWWWWWWW"; 10], &[('W', 0xe0e0e0)], (4, 10));
    let sheet = h.engine.assets.add_sheet("block", SpriteSheet { frames: vec![block], durations_ms: vec![100], size: (8, 10), ..Default::default() });
    let anim = h.engine.assets.sheet(sheet).all();
    let slot = h.engine.sim.actors.script_materials.wgsl("tint", TINTED).unwrap();
    let ids: Vec<ActorId> = (0..1000)
        .map(|i| h.engine.actors.spawn(Actor { sheet: Some(sheet), anim, gravity: 0.0, collides: false, ..Actor::at(Vec2::new(8.0 + (i % 40) as f32 * 7.0, 20.0 + (i / 40) as f32 * 6.0)) }).unwrap())
        .collect();
    h.engine.sim.actors.script_materials.set(slot, 0, &[1.0, 0.2, 0.1, 0.5]).unwrap();
    h.step_ticks(30);
    let mut rounds = [Vec::new(), Vec::new()];
    for _ in 0..20 {
        for (with, round) in rounds.iter_mut().enumerate() {
            for id in &ids {
                h.engine.actors.set_material(*id, (with == 1).then_some(slot)).unwrap();
            }
            let mut times = Vec::with_capacity(300);
            for _ in 0..300 {
                h.step();
                let start = std::time::Instant::now();
                let found = h.engine.renderer.script_material_ids(&h.engine.sim.actors.script_materials, h.engine.sim.actors.material_slots_in_use());
                let mut f = h.engine.renderer.begin_frame();
                f.draw_actors(&h.engine.sim.actors, h.engine.assets.sheets(), &found);
                drop(f);
                times.push(start.elapsed().as_secs_f64() * 1e3);
            }
            times.sort_by(f64::total_cmp);
            round.push(times[times.len() / 2]);
        }
    }
    let ratios: Vec<f64> = rounds[1].iter().zip(&rounds[0]).map(|(w, p)| w / p - 1.0).collect();
    let median = |v: &[f64]| {
        let mut v = v.to_vec();
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    println!(
        "draw_actors as a frame runs it, 1,000 actors, median of 20 rounds of 300 frames: {:.4} ms without a material, {:.4} ms with one, {:+.1}% (rounds {:+.1}% to {:+.1}%)",
        median(&rounds[0]),
        median(&rounds[1]),
        median(&ratios) * 100.0,
        ratios.iter().copied().fold(f64::INFINITY, f64::min) * 100.0,
        ratios.iter().copied().fold(f64::NEG_INFINITY, f64::max) * 100.0
    );
    assert_eq!(h.engine.renderer.material_sprite_count(), 1000, "the last frame drew every actor with the material");
}

#[cfg(all(feature = "gfx-custom-shaders", feature = "gfx-hot-reload"))]
#[test]
fn a_saved_shader_file_changes_a_loaded_material_while_the_game_runs() {
    if skip_without_gpu() {
        return;
    }
    let shader = |g: &str| format!("fn material(in: MaterialIn) -> MaterialOut {{ var out = standard(in); out.albedo = vec3f({g}); return out; }}");
    std::fs::create_dir_all("target/shots/83d").unwrap();
    let path = "target/shots/83d/lua_reload.wgsl";
    std::fs::write(path, shader("1.0, 0.0, 0.0")).unwrap();
    let mut h = scaled(true, 8);
    h.engine.hot_reload.enabled = true;
    h.engine.scripts.load_source("loader", &format!("return {{ spawn = function(self) self.gravity = 0; self.material = material.load('{path}') end }}")).unwrap();
    spawn(&mut h, "loader");
    h.step_ticks(3);
    let before = centre(&mut h);
    assert!(before[0] > 200 && before[1] < 60, "red: {before:?}");
    h.save_output("target/shots/83d/material_reload_before.png").unwrap();
    std::fs::write(path, shader("0.0, 0.0, 1.0 ")).unwrap();
    h.step_ticks(POLL_INTERVAL_FRAMES + 1);
    let after = centre(&mut h);
    assert!(after[2] > 200 && after[0] < 60, "blue: {after:?}");
    h.save_output("target/shots/83d/material_reload_after.png").unwrap();
    assert_eq!(h.engine.actors.script_materials.len(), 1);
    no_script_errors(&mut h);
    assert!(h.engine.renderer.shader_errors().is_empty(), "{:?}", h.engine.renderer.shader_errors());
}

#[cfg(feature = "gfx-custom-shaders")]
#[test]
fn a_material_made_again_with_other_text_is_compiled_in_its_place() {
    if skip_without_gpu() {
        return;
    }
    let shader = |g: &str| format!("fn material(in: MaterialIn) -> MaterialOut {{ var out = standard(in); out.albedo = vec3f({g}); return out; }}");
    let mut h = game();
    h.engine.scripts.load_source("plain", "return { spawn = function(self) self.gravity = 0 end }").unwrap();
    let id = spawn(&mut h, "plain");
    let materials = &mut h.engine.ctx().sim.actors.script_materials;
    assert_eq!(materials.wgsl("tint", &shader("1.0, 0.0, 0.0")), Ok(0));
    h.engine.actors.set_material(id, Some(0)).unwrap();
    h.step();
    let red = centre(&mut h);
    assert!(red[0] > 200 && red[2] < 60, "red: {red:?}");
    let count = h.engine.renderer.material_count();

    let materials = &mut h.engine.ctx().sim.actors.script_materials;
    assert_eq!(materials.wgsl("tint", &shader("0.0, 0.0, 1.0")), Ok(0), "the same slot");
    h.step();
    let blue = centre(&mut h);
    assert!(blue[2] > 200 && blue[0] < 60, "blue: {blue:?}");
    assert_eq!(h.engine.renderer.material_count(), count, "compiled in place, not as a new material");

    let materials = &mut h.engine.ctx().sim.actors.script_materials;
    materials.wgsl("tint", "fn material( not wgsl").unwrap();
    h.step_ticks(3);
    assert_eq!(centre(&mut h), blue, "a refused text leaves the old shader drawing");
    assert_eq!(h.engine.renderer.shader_errors().len(), 1, "{:?}", h.engine.renderer.shader_errors());
}

#[cfg(feature = "gfx-custom-shaders")]
#[test]
fn only_the_slots_an_actor_is_drawn_with_are_compiled() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game();
    h.engine.scripts.load_source("plain", "return { spawn = function(self) self.gravity = 0 end }").unwrap();
    let id = spawn(&mut h, "plain");
    let materials = &mut h.engine.ctx().sim.actors.script_materials;
    for i in 0..4 {
        materials.wgsl(&format!("m{i}"), TINTED).unwrap();
    }
    let before = h.engine.renderer.material_count();
    h.step();
    assert_eq!(h.engine.renderer.material_count(), before, "no actor uses one");
    h.engine.actors.set_material(id, Some(2)).unwrap();
    h.step();
    assert_eq!(h.engine.renderer.material_count(), before + 1);
}

#[cfg(all(feature = "gfx-custom-shaders", feature = "gfx-hot-reload"))]
#[test]
fn a_file_refused_for_not_being_there_is_read_again_by_hot_reload_once_it_is() {
    if skip_without_gpu() {
        return;
    }
    std::fs::create_dir_all("target/shots/83d").unwrap();
    let path = "target/shots/83d/lua_late.wgsl";
    let _ = std::fs::remove_file(path);
    let mut h = scaled(true, 8);
    h.engine.scripts.load_source("loader", &format!("return {{ spawn = function(self) self.gravity = 0; self.material = material.load('{path}') end }}")).unwrap();
    spawn(&mut h, "loader");
    h.step_ticks(3);
    let plain = centre(&mut h);
    assert_eq!(h.engine.renderer.shader_errors().len(), 1, "{:?}", h.engine.renderer.shader_errors());
    h.step_ticks(5);
    assert_eq!(h.engine.renderer.shader_errors().len(), 1, "told once");
    std::fs::write(path, "fn material(in: MaterialIn) -> MaterialOut { var out = standard(in); out.albedo = vec3f(0.0, 1.0, 0.0); return out; }").unwrap();
    h.step_ticks(3 * POLL_INTERVAL_FRAMES);
    assert_eq!(centre(&mut h), plain, "with hot reload off nothing is looked at");
    h.engine.hot_reload.enabled = true;
    h.step_ticks(POLL_INTERVAL_FRAMES + 1);
    let green = centre(&mut h);
    assert!(green[1] > 200 && green[0] < 60, "green: {green:?}");
    assert!(h.engine.renderer.shader_errors().is_empty(), "the mended file's refusal leaves the screen: {:?}", h.engine.renderer.shader_errors());
    h.engine.assert_no_errors().unwrap();
}

#[test]
fn a_path_must_lie_in_the_game_folder_and_a_changed_text_keeps_its_slot() {
    let mut h = game_with(false);
    h.engine
        .scripts
        .load_source(
            "paths",
            "return { spawn = function(self)
                self.gravity = 0
                local out = {}
                for _, p in { '/etc/passwd', '../secret.wgsl', 'a/../../b.wgsl' } do
                    local slot, why = material.load(p)
                    out[#out + 1] = (slot == nil and why ~= nil) and 1 or 0
                end
                local a = material.wgsl('x', 'one')
                local b = material.wgsl('x', 'two')
                self.health = out[1] + out[2] + out[3] + (a == b and 10 or 0)
            end }",
        )
        .unwrap();
    let id = spawn(&mut h, "paths");
    h.step();
    assert_eq!(h.engine.actors.get(id).unwrap().health, 13.0);
    assert_eq!(h.engine.actors.script_materials.len(), 1);
    no_script_errors(&mut h);
}

#[test]
fn a_long_set_that_fails_writes_nothing() {
    let mut h = game_with(false);
    h.engine
        .scripts
        .load_source(
            "atomic",
            "return { spawn = function(self)
                self.gravity = 0
                local slot = material.wgsl('x', 'fn material(in: MaterialIn) -> MaterialOut { return standard(in); }')
                local failed = 0
                if not pcall(material.set, slot, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0/0) then failed += 1 end
                if not pcall(material.set, slot, 60, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10) then failed += 1 end
                if not pcall(material.set, slot, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 'x') then failed += 1 end
                if not pcall(material.set, slot, 0, 0, 1, 0, 1, 1, 0, 0, 0, 1e39) then failed += 1 end
                if not pcall(material.set, slot, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, -1e39) then failed += 1 end
                if not pcall(material.set, slot, 0, 1, 2, 1e39) then failed += 1 end
                self.health = failed
            end }",
        )
        .unwrap();
    let id = spawn(&mut h, "atomic");
    h.step();
    assert_eq!(h.engine.actors.get(id).unwrap().health, 6.0);
    assert!(h.engine.actors.script_materials.get(0).unwrap().uniform.iter().all(|v| *v == 0.0));
    no_script_errors(&mut h);
}

#[test]
fn a_save_that_repeats_a_material_or_names_one_it_lacks_is_refused() {
    let mut a = game_with(false);
    a.engine.scripts.load_source("pulser", PULSER).unwrap();
    spawn(&mut a, "pulser");
    a.step_ticks(3);
    let good = a.engine.save_world_cpu().unwrap();
    let mut b = game_with(false);
    b.engine.scripts.load_source("pulser", PULSER).unwrap();

    let mut repeated = good.clone();
    let first = repeated.cpu.actors.script_materials[0].clone();
    repeated.cpu.actors.script_materials.push(first);
    assert!(b.engine.load_world(&repeated).unwrap_err().to_string().contains("repeats"));

    let mut missing = good.clone();
    missing.cpu.actors.script_materials.clear();
    assert!(b.engine.load_world(&missing).is_err());

    let mut outside = good.clone();
    outside.cpu.actors.script_materials[0].path = Some("../x.wgsl".into());
    outside.cpu.actors.script_materials[0].name = None;
    outside.cpu.actors.script_materials[0].source = None;
    assert!(b.engine.load_world(&outside).is_err());

    assert!(b.engine.actors.script_materials.is_empty(), "a refused save changed nothing");
    b.engine.load_world(&good).unwrap();
}

/// A file outside the game's folder whose shader paints everything green.
fn outside_file(tag: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("voidlith-83d-outside-{tag}-{}.wgsl", std::process::id()));
    std::fs::write(&path, "fn material(in: MaterialIn) -> MaterialOut { var out = standard(in); out.albedo = vec3f(0.0, 1.0, 0.0); return out; }").unwrap();
    path
}

#[test]
fn a_scripts_text_cannot_include_a_file_outside_the_game_folder() {
    let outside = outside_file("text");
    let escape = format!("{}{}", "../".repeat(24), outside.display().to_string().trim_start_matches('/'));
    let mut h = game_with(false);
    h.engine
        .scripts
        .load_source(
            "includer",
            &format!(
                "return {{ spawn = function(self)
                    self.gravity = 0
                    local refused = 0
                    for i, text in {{ [[#include \"{}\"]], [[#include \"{escape}\"]] }} do
                        local slot, why = material.wgsl('inc' .. i, text)
                        if slot == nil and string.find(why, \"game's folder\") then refused += 1 end
                    end
                    self.health = refused
                end }}",
                outside.display()
            ),
        )
        .unwrap();
    let id = spawn(&mut h, "includer");
    h.step();
    assert_eq!(h.engine.actors.get(id).unwrap().health, 2.0, "an absolute path and a '..' escape are both refused with a reason");
    assert!(h.engine.actors.script_materials.is_empty());
    no_script_errors(&mut h);
}

#[cfg(feature = "gfx-custom-shaders")]
#[test]
fn a_file_a_scripts_text_includes_cannot_include_one_outside_the_game_folder() {
    if skip_without_gpu() {
        return;
    }
    let outside = outside_file("nested");
    let dir = "target/shots/83d/nest";
    std::fs::create_dir_all(format!("{dir}/sub")).unwrap();
    std::fs::write(format!("{dir}/absolute.wgsl"), format!("#include \"{}\"\n", outside.display())).unwrap();
    std::fs::write(format!("{dir}/escape.wgsl"), format!("#include \"{}{}\"\n", "../".repeat(24), outside.display().to_string().trim_start_matches('/'))).unwrap();
    std::fs::write(format!("{dir}/tint.wgsl"), "fn material(in: MaterialIn) -> MaterialOut { var out = standard(in); out.albedo = vec3f(1.0, 0.0, 0.0); return out; }\n").unwrap();
    std::fs::write(format!("{dir}/sub/inside.wgsl"), "#include \"../tint.wgsl\"\n").unwrap();
    for (inner, refused) in [("absolute", true), ("escape", true), ("sub/inside", false)] {
        let mut h = game();
        h.engine.scripts.load_source("plain", "return { spawn = function(self) self.gravity = 0 end }").unwrap();
        let id = spawn(&mut h, "plain");
        h.step();
        let plain = centre(&mut h);
        h.engine.scripts.load_source("nested", &format!("return {{ spawn = function(self) self.gravity = 0; self.material = material.wgsl('nested', [[#include \"{dir}/{inner}.wgsl\"]]) end }}")).unwrap();
        h.engine.actors.despawn(id);
        spawn(&mut h, "nested");
        h.step_ticks(2);
        let seen = centre(&mut h);
        let errors = h.engine.renderer.shader_errors().to_vec();
        if refused {
            assert_eq!(seen, plain, "{inner}: drawn plain, not with the outside file's green");
            assert_eq!(errors.len(), 1, "{inner}: {errors:?}");
            assert!(errors[0].contains("game's folder") && errors[0].contains(&format!("{inner}.wgsl:1")), "{inner}: {errors:?}");
        } else {
            assert!(seen[0] > 200 && seen[1] < 60, "{inner}: an include inside the folder draws: {seen:?}");
            assert!(errors.is_empty(), "{inner}: {errors:?}");
        }
        no_script_errors(&mut h);
    }
}

#[test]
fn a_save_whose_material_includes_a_file_outside_the_game_folder_is_refused() {
    let outside = outside_file("save");
    let mut a = game_with(false);
    a.engine.scripts.load_source("pulser", PULSER).unwrap();
    spawn(&mut a, "pulser");
    a.step_ticks(3);
    let mut save = a.engine.save_world_cpu().unwrap();
    save.cpu.actors.script_materials[0].source = Some(format!("#include \"{}\"\n", outside.display()));
    let mut b = game_with(false);
    b.engine.scripts.load_source("pulser", PULSER).unwrap();
    let why = b.engine.load_world(&save).unwrap_err().to_string();
    assert!(why.contains("game's folder"), "{why}");
    assert!(b.engine.actors.script_materials.is_empty(), "a refused save changed nothing");
}

#[test]
fn an_actor_set_from_rust_to_a_slot_nothing_made_saves_a_world_that_loads() {
    let mut a = game_with(false);
    let sheet = a.engine.assets.find("block").unwrap();
    let anim = a.engine.assets.sheet(sheet).all();
    let id = a.engine.actors.spawn(Actor { sheet: Some(sheet), anim, gravity: 0.0, ..Actor::at(Vec2::new(32.0, 26.0)) }).unwrap();
    let why = a.engine.actors.set_material(id, Some(3)).unwrap_err();
    assert!(why.contains("no material 3"), "{why}");
    a.step();
    let save = a.engine.save_world_cpu().unwrap();
    let mut b = game_with(false);
    b.engine.load_world(&save).unwrap();
    assert_eq!(b.engine.actors.material(id), a.engine.actors.material(id));
    assert_eq!(b.engine.state_hash(), a.engine.state_hash());

    let slot = a.engine.actors.script_materials.wgsl("tint", TINTED).unwrap();
    a.engine.actors.set_material(id, Some(slot)).unwrap();
    a.step();
    let save = a.engine.save_world_cpu().unwrap();
    b.engine.load_world(&save).unwrap();
    assert_eq!(b.engine.actors.material(id), Some(slot));
    assert_eq!(b.engine.state_hash(), a.engine.state_hash());
}

#[test]
fn a_new_game_on_the_compact_config_draws_a_lua_material() {
    if skip_without_gpu() {
        return;
    }
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig::compact();
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.hot_reload.enabled = false;
    let block = h.engine.renderer.sprite_from_rows(&["WWWWWWWW"; 10], &[('W', 0xe0e0e0)], (4, 10));
    h.engine.assets.add_sheet("block", SpriteSheet { frames: vec![block], durations_ms: vec![100], size: (8, 10), ..Default::default() });
    h.engine.scripts.load_source("pulser", PULSER).unwrap();
    let id = spawn(&mut h, "pulser");
    h.step_ticks(3);
    h.render();
    let tinted = h.engine.renderer.read_final().2;
    assert_eq!(h.engine.renderer.material_sprite_count(), 1, "the actor went through its material");
    h.engine.actors.set_material(id, None).unwrap();
    h.step();
    h.render();
    assert_ne!(h.engine.renderer.read_final().2, tinted, "the material changes the picture");
    assert_eq!(h.engine.renderer.dropped(), 0);
    no_script_errors(&mut h);
    h.engine.assert_no_errors().unwrap();
}

#[cfg(all(feature = "gfx-custom-shaders", feature = "rewind"))]
#[test]
fn a_material_named_anew_in_each_of_twenty_plays_is_never_refused() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game();
    let before = h.engine.snapshot();
    let count = h.engine.renderer.material_count();
    for play in 1..=20 {
        h.engine.restore(&before).unwrap();
        h.engine
            .scripts
            .load_source(
                "namer",
                &format!(
                    "local SHADER = [[{TINTED}]]
                    return {{ spawn = function(self)
                        self.gravity = 0
                        local slot = material.wgsl('timeline{play}', SHADER)
                        material.set(slot, 0, 1, 0.1, 0.1, 1)
                        self.material = slot
                    end }}"
                ),
            )
            .unwrap();
        spawn(&mut h, "namer");
        h.step_ticks(2);
        let seen = centre(&mut h);
        assert!(seen[0] > 200 && seen[1] < 100, "play {play}: drawn with its material: {seen:?}");
        let errors = h.engine.renderer.shader_errors();
        assert!(errors.is_empty(), "play {play}: {errors:?}");
        assert_eq!(h.engine.actors.script_materials.len(), 1);
    }
    assert_eq!(h.engine.renderer.material_count(), count + 1, "one material, used again by each play");
    no_script_errors(&mut h);
}

#[cfg(feature = "gfx-custom-shaders")]
#[test]
fn a_mended_material_takes_its_refusal_off_the_screen() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game();
    let script = |text: &str| format!("local TEXT = [[{text}]]\nreturn {{ spawn = function(self) self.gravity = 0 end, update = function(self) self.material = material.wgsl('mend', TEXT) end }}");
    h.engine.scripts.load_source("mend", &script("fn material( not wgsl")).unwrap();
    spawn(&mut h, "mend");
    h.step_ticks(3);
    assert_eq!(h.engine.renderer.shader_errors().len(), 1, "{:?}", h.engine.renderer.shader_errors());
    assert!(h.engine.assert_no_errors().is_err());
    h.engine.scripts.load_source("mend", &script("fn material(in: MaterialIn) -> MaterialOut { var out = standard(in); out.albedo = vec3f(1.0, 0.0, 0.0); return out; }")).unwrap();
    h.step_ticks(3);
    let seen = centre(&mut h);
    assert!(seen[0] > 200 && seen[1] < 60, "mended and drawn: {seen:?}");
    assert!(h.engine.renderer.shader_errors().is_empty(), "{:?}", h.engine.renderer.shader_errors());
    h.engine.assert_no_errors().unwrap();
    no_script_errors(&mut h);
}
