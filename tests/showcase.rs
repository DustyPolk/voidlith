//! The showcase's skeleton: its scripted run goes from the title through
//! every door to the end, and replays from its recorded input; each tool does what it says
//! on test terrain; every action can be done on a gamepad.

#[path = "../examples/showcase.rs"]
#[allow(dead_code)]
mod showcase;

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::engine::tuning::TuneValue;
use showcase::{EXHIBITS, Phase, Showcase, TOOLS, Tool};

#[test]
fn the_scripted_run_goes_through_every_door_to_the_end_and_replays_from_its_input() {
    // The run saves its pictures and checks its own replay; it fails if either goes wrong.
    let run = showcase::run_headless("target/shots/50a").unwrap();
    // In the feel exhibit it hits the dummy, dashes, and breaks the
    // statue, which puts itself together again.
    assert_eq!(run.exhibits, EXHIBITS.len());
    assert!(run.dummy_hits >= 1 && run.dashes >= 1 && run.shattered >= 1 && run.mended >= 1, "{run:?}");
    let dir = std::path::Path::new("target/shots/50a");
    for name in ["hit", "dash_trail", "slow_motion", "assemble", "heat_haze"] {
        assert!(dir.join(format!("showcase_feel_{name}.png")).exists(), "no picture of the feel exhibit's {name}");
    }
    // In the fire-and-air exhibit a picture of each of the first eight rows
    // of the elements' list, and the torch and water used.
    for name in ["grass_catches", "wood_catches", "fire_in_the_wind", "fire_under_a_shelf", "wet_grass_steams", "open_hut_smoke", "sealed_room", "water_on_fire"] {
        assert!(dir.join(format!("showcase_world_{name}.png")).exists(), "no picture of {name}");
    }
    assert!(run.tools.contains(&"TORCH") && run.tools.contains(&"POUR WATER"), "{:?}", run.tools);
    // In the heat-and-change exhibit a picture of each of rows 9 to 17.
    for name in showcase::HEAT_SHOTS {
        assert!(dir.join(format!("showcase_world_{name}.png")).exists(), "no picture of {name}");
    }
    // In the current-and-growth exhibit a picture of each of
    // rows 18 to 29, and the slime told it was shocked. Across the elements' rooms the run uses
    // every tool.
    for name in showcase::CURRENT_SHOTS {
        assert!(dir.join(format!("showcase_world_{name}.png")).exists(), "no picture of {name}");
    }
    assert!(run.shocks >= 1, "{run:?}");
    assert_eq!(run.tools.len(), TOOLS.len(), "{:?}", run.tools);
    // In the weather exhibit: clear, rain at night under the lamp, wet
    // ground that mirrors, and a storm with a strike and its impact frame.
    for name in showcase::WEATHER_SHOTS {
        assert!(dir.join(format!("showcase_weather_{name}.png")).exists(), "no picture of {name}");
    }
    // In the sound exhibit the cave echoes and the open field hardly does,
    // and the waterfall is muffled through the hill and plain beside it; the log says so.
    let heard = run.heard;
    assert!(heard.cave_reverb > heard.field_reverb + 0.05, "{heard:?}");
    assert!(heard.muffled_field >= heard.muffled_cave && heard.muffled_cave > 0.3 && heard.muffled_beside < 0.05, "{heard:?}");
    // In the time exhibit it burns, blasts and strikes, rewinds past all
    // three with the rewind key, and the replay from the snapshot comes back to the same
    // state hash; a picture of each moment.
    assert!(run.rewind_matched);
    for name in showcase::TIME_SHOTS {
        assert!(dir.join(format!("showcase_time_{name}.png")).exists(), "no picture of {name}");
    }
    // In the finale it blasts through the fort's wall in the storm and
    // lights the beacon, then goes out to the end.
    assert!(run.beacon_lit);
    for name in showcase::FINALE_SHOTS {
        assert!(dir.join(format!("showcase_finale_{name}.png")).exists(), "no picture of {name}");
    }
    let log = std::fs::read_to_string(dir.join("showcase_sound_log.txt")).unwrap();
    for line in ["in the cave", "beside the waterfall", "music: the finale exhibit's loop starts", "muffled"] {
        assert!(log.contains(line), "the sound log has no \"{line}\"");
    }
    assert!(dir.join("showcase_00_title.png").exists() && dir.join("showcase_99_end.png").exists());
    // The screens between the exhibits: the title's dither into the first
    // exhibit and the circle to the end, each half way, and the pause screen, opened once.
    // In the sprites exhibit a picture of each effect as the player passes
    // it, and of the silhouettes while the pillar hides the player.
    // In the burning exhibit a slime catches, the fire goes to another, and
    // the pool puts one out.
    // In the day-and-night exhibit the low sun, nightfall and the spot
    // lights at night.
    // In the tiles-and-smoke exhibit the animated tiles on two frames, the
    // parallax layer at both ends of the camera's pan, and the smoke parting round the player.
    for name in showcase::TILE_SHOTS {
        assert!(dir.join(format!("showcase_tiles_{name}.png")).exists(), "no picture of the tiles exhibit's {name}");
    }
    for (name, _) in showcase::DAY_SHOTS {
        assert!(dir.join(format!("showcase_day_{name}.png")).exists(), "no picture of the day-and-night exhibit's {name}");
    }
    for name in showcase::BURN_SHOTS {
        assert!(dir.join(format!("showcase_burning_{name}.png")).exists(), "no picture of the burning exhibit's {name}");
    }
    for name in showcase::SPRITE_SHOTS {
        assert!(dir.join(format!("showcase_sprites_{name}.png")).exists(), "no picture of the sprites exhibit's {name}");
    }
    for name in showcase::SCREEN_SHOTS {
        assert!(dir.join(format!("showcase_screen_{name}.png")).exists(), "no picture of the {name} screen");
    }
    // In the buoyancy exhibit a picture of each check: the crate floats, the stone sinks slowly
    // and rests, the log rests between oil and water, a splash is reported, depth says the head
    // is under, no jump is allowed there, a jump out at the surface, and the splash sound.
    for name in showcase::BUOY_SHOTS {
        assert!(dir.join(format!("showcase_buoyancy_{name}.png")).exists(), "no picture of the buoyancy exhibit's {name}");
    }
    // In the rewind exhibit a fall is turned back with the rewind key held, the player's echo
    // stands on the plate that holds the gate open while the player goes through it, and the
    // player walks through the slow bubble over the sand and the fire; a picture of each.
    assert!(run.rewinds >= 2 && run.echoes == 1 && run.echo_held_gate && run.slowed_ticks >= 30, "{run:?}");
    std::fs::create_dir_all("target/shots/71a").unwrap();
    for name in showcase::REWIND_SHOTS {
        let file = format!("showcase_rewind_{name}.png");
        assert!(dir.join(&file).exists(), "no picture of the rewind exhibit's {name}");
        std::fs::copy(dir.join(&file), format!("target/shots/71a/{file}")).unwrap();
    }
    // In the light exhibit the lava and the waterfall cycle: the pixels of each
    // differ between the two pictures. In the elements' rooms the material sounds are heard,
    // and the weather exhibit turns cold and the snow lies.
    assert!(run.cycled.0 > 40 && run.cycled.1 > 40, "{run:?}");
    assert!(run.element_voices >= 1, "{run:?}");
    assert!(run.snow_laid > 300, "{run:?}");
    std::fs::create_dir_all("target/shots/71b").unwrap();
    let shots = showcase::CYCLE_SHOTS.map(|(name, _)| format!("showcase_light_{name}.png")).into_iter().chain(["snow_piled"].map(|name| format!("showcase_weather_{name}.png")));
    for file in shots {
        assert!(dir.join(&file).exists(), "no picture {file}");
        std::fs::copy(dir.join(&file), format!("target/shots/71b/{file}")).unwrap();
    }
    assert_eq!(run.pauses, 1, "{run:?}");
    for (k, (name, _, _)) in EXHIBITS.iter().enumerate() {
        let file = format!("showcase_{:02}_{}.png", k + 1, name.to_lowercase().replace(' ', "_"));
        assert!(dir.join(&file).exists(), "no picture of exhibit {name}: {file}");
    }
}

/// The light exhibit. Each switch makes a difference that shows, the held
/// dither holds, the buffer inspector goes through every view, and the stats overlay has
/// the GPU time of each pass.
#[test]
fn the_light_exhibits_switches_each_make_a_visible_difference() {
    let r = showcase::light_pictures("target/shots/50b").unwrap();
    assert!(r.gi > 3000, "global illumination changes {} pixels", r.gi);
    assert!(r.ramps > 300, "ramp-aware lighting changes {} pixels", r.ramps);
    assert!(r.flicker_plain > 20 && r.flicker_held * 5 < r.flicker_plain, "the dither changes {} pixels a frame held, {} not", r.flicker_held, r.flicker_plain);
    assert_eq!(r.views, voidlith::gfx::BufferView::ALL.len(), "every buffer view, then the picture again");
    assert!(r.gpu_ms > 0.0 && r.passes >= 10, "{} ms over {} passes", r.gpu_ms, r.passes);
    for name in ["gi_on", "gi_off", "ramps_on", "ramps_off", "dither_held_changes", "dither_plain_changes", "stats"] {
        assert!(std::path::Path::new(&format!("target/shots/50b/showcase_light_{name}.png")).exists(), "{name}");
    }
}

#[test]
fn every_action_has_a_gamepad_binding() {
    let h = showcase::headless().unwrap();
    let actions: Vec<&str> = h.engine.input.actions().collect();
    assert!(actions.len() >= 7, "{actions:?}");
    for action in actions {
        assert!(h.engine.input.bound_on_pad(action), "\"{action}\" cannot be done on a gamepad");
    }
}

/// A game begun, the player standing on the floor of the first exhibit facing right, with
/// the pixels the player's tools reach painted by `paint` round the aim point.
fn standing(paint: impl FnOnce(&mut Terrain, Vec2)) -> (HeadlessGame<Showcase>, Vec2) {
    let mut h = showcase::headless().unwrap();
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    for _ in 0..30 {
        h.step();
    }
    assert_eq!(h.engine.game.phase, Phase::Play);
    let game = h.engine.game.clone();
    let aim = game.aim(&h.engine.ctx()).unwrap();
    paint(h.engine.world.terrain.as_mut().unwrap(), aim);
    (h, aim)
}

/// A switch changes only what it switches: a wind and an ambient light tuned in the panel stay
/// when G turns global illumination off.
#[test]
fn a_switch_keeps_a_tuned_wind_and_ambient() {
    let (mut h, _) = standing(|_, _| {});
    let (wind, ambient) = (Vec2::new(1.5, 0.0), Color::linear(0.4, 0.3, 0.2));
    let s = &mut h.engine.renderer.settings;
    (s.wind, s.ambient) = (wind, ambient);
    let gi = s.gi;
    h.engine.input.set_key(Key::G, true);
    h.step();
    h.engine.input.set_key(Key::G, false);
    h.step();
    let s = &h.engine.renderer.settings;
    assert_ne!(s.gi, gi, "G switched global illumination");
    assert_eq!(s.wind, wind, "the tuned wind stays");
    assert_eq!(s.ambient, ambient, "the tuned ambient stays");
}

fn count(h: &HeadlessGame<Showcase>, m: Material) -> usize {
    let t = h.engine.world.terrain.as_ref().unwrap();
    let (w, hh) = t.size();
    (0..hh as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(m)).count()
}

/// Switches to `tool` with the tool key, then holds the use key for `ticks` ticks.
fn use_tool(h: &mut HeadlessGame<Showcase>, tool: Tool, ticks: u32) {
    while TOOLS[h.engine.game.tool] != tool {
        h.engine.input.set_key(Key::Q, true);
        h.step();
        h.engine.input.set_key(Key::Q, false);
        h.step();
    }
    h.engine.input.set_key(Key::K, true);
    for _ in 0..ticks {
        h.step();
    }
    h.engine.input.set_key(Key::K, false);
    h.step();
}

#[test]
fn the_torch_sets_wood_alight() {
    let (mut h, _) = standing(|t, at| t.paint_material(at, 6.0, [120, 84, 50, 255], Material::Wood));
    assert_eq!(count(&h, Material::Fire), 0);
    use_tool(&mut h, Tool::Torch, 1);
    assert!(count(&h, Material::Fire) > 0, "the wood caught");
}

#[test]
fn the_zap_charges_water() {
    let (mut h, aim) = standing(|_, _| {});
    // The zap is the second tool: one press of the tool key. Then water where it aims, and
    // the use key at once, before the water has run off.
    h.engine.input.set_key(Key::Q, true);
    h.step();
    h.engine.input.set_key(Key::Q, false);
    assert_eq!(TOOLS[h.engine.game.tool], Tool::Zap);
    h.engine.world.terrain.as_mut().unwrap().paint_material(aim, 5.0, [40, 110, 220, 255], Material::Water);
    h.engine.input.set_key(Key::K, true);
    h.step();
    h.engine.input.set_key(Key::K, false);
    let t = h.engine.world.terrain.as_ref().unwrap();
    let (w, hh) = t.size();
    let charged = (0..hh as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).filter(|&(x, y)| t.fields.get(voidlith::world::fields::Field::Charge, x, y) > 0).count();
    assert!(charged > 20, "the water is charged: {charged} pixels");
}

#[test]
fn each_pour_pours_its_liquid() {
    for (tool, liquid) in [(Tool::Water, Material::Water), (Tool::Oil, Material::Oil), (Tool::Acid, Material::Acid)] {
        // The world has water of its own, in the current-and-growth exhibit's pools.
        let (mut h, _) = standing(|_, _| {});
        let before = count(&h, liquid);
        use_tool(&mut h, tool, 10);
        assert!(count(&h, liquid) > before + 20, "{tool:?} poured {} pixels", count(&h, liquid) - before);
    }
}

#[test]
fn the_blast_and_the_pick_take_rock_away() {
    let rock_block = |t: &mut Terrain, at: Vec2| t.paint_material(at, 8.0, [92, 86, 80, 255], Material::Rock);
    let (mut h, _) = standing(rock_block);
    let before = count(&h, Material::Rock);
    use_tool(&mut h, Tool::Blast, 1);
    assert!(count(&h, Material::Rock) < before - 50, "the blast took {} pixels", before - count(&h, Material::Rock));

    let (mut h, _) = standing(rock_block);
    let before = count(&h, Material::Rock);
    h.engine.input.set_key(Key::J, true);
    h.step();
    h.engine.input.set_key(Key::J, false);
    h.step();
    assert!(count(&h, Material::Rock) < before - 20, "the pick dug {} pixels", before - count(&h, Material::Rock));
}

/// The hoppers in the time exhibit are Lua, from a file; saving the file
/// while the game runs changes them, without a restart. The test loads a copy of the file
/// under the same name, so that the real one is never touched, and saves a higher hop into it.
#[cfg(feature = "lua")]
#[test]
fn saving_the_hoppers_script_changes_them_while_the_game_runs() {
    let (mut h, _) = standing(|_, _| {});
    h.engine.hot_reload.enabled = true;
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("showcase_hopper.luau");
    let source = std::fs::read_to_string(showcase::HOPPER_SCRIPT).unwrap();
    std::fs::write(&path, &source).unwrap();
    h.engine.scripts.load_file("hopper", &path).unwrap();
    // Into the time exhibit, where the hoppers are spawned.
    let player = h.engine.game.player.unwrap();
    let a = h.engine.actors.get_mut(player).unwrap();
    let at = Vec2::new(showcase::TIME_X + 150.0, showcase::FLOOR as f32);
    (a.pos, a.prev) = (at, at);
    for _ in 0..10 {
        h.step();
    }
    let hopper = h.engine.game.hoppers[0].expect("the hoppers were spawned");
    // How high the first hopper gets off the floor over two seconds.
    let peak = |h: &mut HeadlessGame<Showcase>| {
        let mut top = 0.0f32;
        for _ in 0..120 {
            h.step();
            top = top.max(showcase::FLOOR as f32 - h.engine.actors.get(hopper).unwrap().pos.y);
        }
        top
    };
    let before = peak(&mut h);
    std::thread::sleep(std::time::Duration::from_millis(30));
    let higher = source.replace("local HOP = -2.0", "local HOP = -3.5");
    assert_ne!(higher, source, "the script still has `local HOP = -2.0`");
    std::fs::write(&path, higher).unwrap();
    // Files are looked at every 30 ticks.
    for _ in 0..40 {
        h.step();
    }
    let after = peak(&mut h);
    assert!(after > before + 4.0, "the hop was {before} pixels high and is {after}");
    assert_eq!(h.engine.game.hoppers[0], Some(hopper), "the same actor, not a new one");
    assert!(h.engine.scripts.take_errors().is_empty());
}

/// The banner and the light exhibit's tile map come from files, and saving
/// them while the game runs changes what is on screen, with no restart. The game is made on
/// a copy of the files, so that the real ones are never touched.
#[test]
fn saving_the_banner_and_the_map_changes_them_while_the_game_runs() {
    let r = showcase::reload_pictures("target/shots/50f3").unwrap();
    assert!(r.banner > 100 && r.tiles > 100, "{r:?}");
}

/// `--room` (`headless_at`) begins play in the exhibit asked for: the burning exhibit puts
/// in its slimes as when walked to, and the torch on its first patch sets one alight.
#[test]
fn play_can_begin_in_the_burning_exhibit() {
    let mut h = showcase::headless_at(showcase::BURN).unwrap();
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    for _ in 0..40 {
        h.step();
    }
    let g = &h.engine.game;
    assert_eq!((g.phase, g.room), (Phase::Play, showcase::BURN), "begun in the burning exhibit");
    assert!(g.burning.slimes.iter().all(Option::is_some), "its three slimes are in");
    // Over the pen's wall onto the bare floor inside it, then the torch at the first patch.
    h.engine.input.set_key(Key::D, true);
    for _ in 0..80 {
        let x = h.engine.game.player.and_then(|id| h.engine.actors.get(id)).map_or(0.0, |a| a.pos.x);
        h.engine.input.set_key(Key::Space, x < showcase::BURN_X + showcase::PEN.0 as f32 + 4.0 && h.engine.time.tick % 6 < 3);
        if x >= showcase::BURN_X + showcase::PEN.0 as f32 + 10.0 {
            break;
        }
        h.step();
    }
    h.engine.input.set_key(Key::D, false);
    h.engine.input.set_key(Key::Space, false);
    for _ in 0..20 {
        h.step();
    }
    h.engine.input.set_key(Key::K, true);
    h.step();
    h.engine.input.set_key(Key::K, false);
    for _ in 0..240 {
        h.step();
        if h.engine.game.burning.lit > 0 {
            break;
        }
    }
    assert!(h.engine.game.burning.lit > 0, "the torch set a slime alight: {:?}", h.engine.game.burning);
}

/// The showcase loads `assets/tuning/showcase.json` in every build, with the panel
/// or without it, and the tuned numbers are what the game uses.
#[test]
fn the_showcase_loads_its_tuning_file_in_every_build() {
    let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string("assets/tuning/showcase.json").unwrap()).unwrap();
    let radius = file["tune"]["lamp.radius"].as_f64().expect("the file tunes the lamps' radius") as f32;
    assert_ne!(radius, 90.0, "the file holds a value that differs from the code's");
    let mut h = showcase::headless().unwrap();
    h.step();
    h.step();
    assert_eq!(h.engine.tuning.get("lamp.radius"), Some(TuneValue::Number(radius)), "the file's value, kept by the first call");
    assert_eq!(h.engine.tuning.get("player.jump"), Some(TuneValue::Number(3.6)), "a number the file leaves alone keeps the code's value");
    assert!(h.engine.tuning.errors().is_empty(), "{:?}", h.engine.tuning.errors());
}

/// A game begun in the buoyancy exhibit, the props put in, and `ticks` run on.
fn in_the_pits(ticks: u32) -> HeadlessGame<Showcase> {
    let mut h = showcase::headless_at(showcase::BUOY).unwrap();
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    for _ in 0..30 + ticks {
        h.step();
    }
    h
}

fn prop(h: &HeadlessGame<Showcase>, k: usize) -> Actor {
    h.engine.actors.get(h.engine.game.buoyancy.props[k].expect("the props are in")).unwrap().clone()
}

/// Only the buoyancy exhibit lets the player feel liquid, and only there is the splash heard:
/// every other exhibit is as it was before actors floated by default.
#[test]
fn the_player_feels_liquid_and_hears_a_splash_only_in_the_buoyancy_exhibit() {
    let mut h = showcase::headless().unwrap();
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    for _ in 0..40 {
        h.step();
    }
    let player = |h: &HeadlessGame<Showcase>| h.engine.actors.get(h.engine.game.player.unwrap()).unwrap().ignores_liquid;
    assert!(player(&h) && h.engine.audio.materials.splash().is_none(), "the first exhibit: no liquid felt, no splash sound");
    let h = in_the_pits(40);
    assert_eq!(h.engine.game.room, showcase::BUOY);
    assert!(!player(&h) && h.engine.audio.materials.splash().is_some(), "the buoyancy exhibit: liquid felt, splash sound on");
}

/// The crate, the stone and the log, dropped in: the crate floats where its density says, the
/// stone sinks to the bottom more slowly than it would fall in air, and the log across the oil
/// rests lower than a log in plain water and well above the bottom, where oil alone would leave it.
#[test]
fn the_crate_floats_the_stone_sinks_and_the_log_rests_between_oil_and_water() {
    let mut h = in_the_pits(0);
    // A control: a second log in the pit of plain water, beside the first crate's place.
    let (_, half_width, height, density, _, _) = showcase::PROPS[2];
    let control = h.engine.actors.spawn(Actor { half_width, height, density, ..Actor::at(Vec2::new(showcase::BUOY_X + 100.0, showcase::FLOOR as f32 - 30.0)) }).unwrap();
    for _ in 0..300 {
        h.step();
    }
    let (crate_, stone, log) = (prop(&h, 0), prop(&h, 1), prop(&h, 2));
    let plain = h.engine.actors.get(control).unwrap().clone();
    let (floor, bottom) = (showcase::FLOOR as f32, showcase::PIT_BOTTOM as f32);
    assert!((crate_.pos.y - floor - 6.0).abs() < 1.0, "a crate of density 60 is 60% under: {}", crate_.pos.y);
    assert!(stone.on_ground && stone.pos.y == bottom, "the stone rests on the bottom: {} {}", stone.pos.y, stone.on_ground);
    assert!((plain.pos.y - floor - 5.4).abs() < 1.0, "a log of density 90 in plain water is 90% under: {}", plain.pos.y);
    assert!(log.pos.y > plain.pos.y + 2.0 && log.pos.y < bottom - 4.0, "across oil and water it rests lower than in water alone ({}) and off the bottom: {}", plain.pos.y, log.pos.y);
    assert!(log.contact.liquid_drag > plain.contact.liquid_drag + 0.01, "its drag is more than water's alone: {} against {}", log.contact.liquid_drag, plain.contact.liquid_drag);
    // The stone took more than twice the time it takes to fall that far in air.
    let b = h.engine.game.buoyancy;
    let rested = b.stone_rested_at.unwrap() - b.dropped_at.unwrap();
    let air = (2.0 * (bottom - (floor - showcase::PROPS[1].5)) / stone.gravity).sqrt();
    assert!(rested as f32 > 2.0 * air, "{rested} ticks to sink, {air:.0} to fall in air");
}

/// The swim: with the head under, the jump key strokes up and gives no jump; with the head out, a
/// press jumps; a dive goes down; out of the water the keys do nothing here.
#[test]
fn a_swimmer_strokes_while_the_head_is_under_and_jumps_only_with_it_out() {
    use showcase::{SWIM_DIVE, SWIM_STROKE, swim};
    assert_eq!(swim(0, 10.0, true, true, true, 3.6), None, "out of the water");
    assert_eq!(swim(12, 10.0, true, true, false, 3.6), Some(-SWIM_STROKE), "the head under: a press is a stroke");
    assert_eq!(swim(10, 10.0, true, true, false, 3.6), Some(-SWIM_STROKE), "a head just under");
    assert_eq!(swim(12, 10.0, false, false, false, 3.6), None, "the head under, no key: it hangs");
    assert_eq!(swim(6, 10.0, true, true, false, 3.6), Some(-3.6), "the head out: a press jumps");
    assert_eq!(swim(6, 10.0, true, false, false, 3.6), None, "the head out and the key only held: no jump");
    assert_eq!(swim(12, 10.0, false, false, true, 3.6), Some(SWIM_DIVE), "a dive");
}

/// The drop key puts the three props back where they began, and they splash again.
#[test]
fn the_drop_key_puts_the_crate_the_stone_and_the_log_back_and_they_splash_again() {
    let mut h = in_the_pits(300);
    let before = h.engine.game.buoyancy.splashes;
    assert!(before >= 3, "the first drop splashed {before} times");
    h.engine.input.set_key(Key::F, true);
    h.step();
    h.engine.input.set_key(Key::F, false);
    assert!(prop(&h, 0).pos.y < showcase::FLOOR as f32 - 30.0, "the crate is back up in the air: {}", prop(&h, 0).pos.y);
    for _ in 0..200 {
        h.step();
    }
    assert!(h.engine.game.buoyancy.splashes >= before + 3, "{} splashes after {before}", h.engine.game.buoyancy.splashes);
}
