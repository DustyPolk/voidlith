//! Direct pure-CPU round-trip and validation tests for every core `SimState` subsystem's
//! distributed World Save interface (zero GPU, zero `Headless`).

use voidlith::assets::{Anim, AnimDirection, AnimSave, SheetId, SpriteSheet, Tag};
use voidlith::gfx::LightKind;
use voidlith::gfx::palette_regions::PaletteId;
use voidlith::gfx::particles::{Burst, BurstShape, MAX_BURSTS};
use voidlith::input::{InputFrame, InputHistorySave, InputTrack, PadAxis, PadButton};
use voidlith::prelude::*;
use voidlith::sim::StateHash;
use voidlith::sim::actors::{
    Actors, ActorsSave, Broadcast, BroadcastSave, HookArg, MAX_BROADCASTS, MAX_ECHOES, MAX_SENSED, MAX_SPLASHES, PutOut, Sensed,
};
use voidlith::sim::bubbles::{BubbleSave, BubbleShape, BubbleShapeSave, BubbleVisual, BubbleVisualSave, Bubbles, MAX_BUBBLES};
use voidlith::sim::fx::{
    BurstFx, EFFECTS_PER_CLOCK, FxPool, FxSave, MAX_SCRIPT_PRIMS, ScriptPrim, ScriptPrimKind, Shake, SpriteRefSave,
};
use voidlith::sim::lights::{Lights, LightsSave, MAX_PLACED_LIGHTS};
use voidlith::sim::noise::{MAX_NOISES, NoiseRulesSave, NoiseSave, NoiseStateSave, Noises};
use voidlith::sim::time::TimeSave;
use voidlith::sim::transition::{Transition, Wipe};
use voidlith::sim::tween::{Ease, tween};
use voidlith::sim::weather::{Climate, WeatherSave, WeatherSim, WeatherState};

#[test]
fn time_and_bubbles_save_round_trips_and_rejects_invalid_without_mutation() {
    let mut time = Time::new(120);
    time.tick = 420;
    time.set_scale(0.5);
    time.hitstop(5);
    time.pause_world(true);
    time.rewinding(true);
    time.set_rewind_speed(3);
    assert!(time.bubble(1, BubbleShape::circle(Vec2::new(12.0, 34.0), 20.0), 0.25));
    assert!(time.bubble_visual(1, BubbleVisual { palette: Some(PaletteId(2)), rim: Some(Color::hex(0x00ffff)), feather: 3.5 }));
    assert!(time.bubble(2, BubbleShape::rect(Vec2::new(-10.0, -5.0), Vec2::new(8.0, 9.0)), 2.5));

    let save = time.to_save();
    let json = serde_json::to_string(&save).unwrap();
    let decoded: TimeSave = serde_json::from_str(&json).unwrap();
    Time::check_save(&decoded).unwrap();

    let mut dst = Time::new(60);
    dst.load_save(&decoded);
    assert_eq!(dst.to_save(), save);
    assert_eq!(dst.tick, 420);
    assert_eq!(dst.tick_rate, 120);
    assert_eq!(dst.scale(), 0.5);
    assert!(dst.world_paused());
    assert!(dst.is_rewinding());
    assert_eq!(dst.rewind_speed(), 3);
    assert_eq!(dst.bubbles().len(), 2);
    assert_eq!(dst.bubbles().get(1).unwrap().visual.palette, Some(PaletteId(2)));
    assert_eq!(dst.rate_at(Vec2::new(12.0, 34.0)), 0.25);

    let hash_of = |t: &Time| {
        let mut h = StateHash::new();
        t.hash_into(&mut h);
        h.finish()
    };
    assert_eq!(hash_of(&dst), hash_of(&time));

    // Invalid payloads are rejected by `check_save` without mutating `dst`.
    let before = dst.to_save();
    let mut bad_rate = save.clone();
    bad_rate.tick_rate = 0;
    assert!(Time::check_save(&bad_rate).is_err());

    let mut bad_tick = save.clone();
    bad_tick.tick = u64::MAX / 1000 + 1;
    assert!(Time::check_save(&bad_tick).is_err());

    let mut bad_scale = save.clone();
    bad_scale.scale = 0.0;
    assert!(Time::check_save(&bad_scale).is_err());
    bad_scale.scale = f32::NAN;
    assert!(Time::check_save(&bad_scale).is_err());

    let mut bad_bubbles = save.clone();
    bad_bubbles.bubbles = (0..=MAX_BUBBLES)
        .map(|i| BubbleSave {
            id: i as u32,
            shape: BubbleShapeSave::Circle { center: [0.0, 0.0], radius: 4.0 },
            rate: 1.0,
            visual: BubbleVisualSave { palette: None, rim: None, feather: 0.0 },
        })
        .collect();
    assert!(Bubbles::check_save(&bad_bubbles.bubbles).is_err());
    assert!(Time::check_save(&bad_bubbles).is_err());
    assert_eq!(dst.to_save(), before);
}

#[test]
fn input_history_save_round_trips_and_rejects_invalid_without_mutation() {
    let mut input = Input::default();
    assert_eq!(input.to_save_history(), None);
    input.keep_history(6);

    // Populate a wrapped history payload (ticks 4..10 in a capacity-6 ring) via JSON -> check -> load.
    let mut frames = Vec::new();
    for i in 0..6u64 {
        let mut sample = Input::default();
        sample.set_key(Key::Space, i % 2 == 0);
        sample.set_pad_button(PadButton::South, i % 3 == 0);
        sample.set_pad_axis(PadAxis::LeftX, -0.5 + i as f32 * 0.2);
        sample.mouse_window = Vec2::new(i as f32 * 3.0, 10.0);
        sample.mouse_world = Vec2::new(i as f32 * 5.0, 20.0);
        frames.push(sample.frame().to_save());
    }
    let initial = InputHistorySave { capacity: 6, oldest: 4, next: 10, frames };
    let json = serde_json::to_string(&initial).unwrap();
    let decoded: InputHistorySave = serde_json::from_str(&json).unwrap();
    Input::check_save_history(&decoded).unwrap();

    input.load_save_history(Some(&decoded));
    assert_eq!(input.history_range(), 4..10);
    let captured = input.to_save_history().expect("history enabled");
    assert_eq!(captured, initial);
    assert_eq!(input.track(4, 10).len(), 6);

    // InputTrack & InputFrame direct DTO round-trip.
    let track = input.track(5, 9).looped(true);
    let track_save = track.to_save();
    let restored_track = InputTrack::from_save(&track_save);
    assert_eq!(restored_track, track);
    assert_eq!(InputFrame::from_save(&track.frame(0).to_save()), track.frame(0));

    // Invalid payloads rejected with zero mutation.
    let before = input.to_save_history();
    let mut zero_cap = initial.clone();
    zero_cap.capacity = 0;
    assert!(Input::check_save_history(&zero_cap).is_err());

    let mut huge_cap = initial.clone();
    huge_cap.capacity = 65_537;
    assert!(Input::check_save_history(&huge_cap).is_err());

    let mut reversed = initial.clone();
    reversed.oldest = 12;
    reversed.next = 10;
    assert!(Input::check_save_history(&reversed).is_err());

    let mut too_many = initial.clone();
    too_many.frames.push(initial.frames[0].clone());
    too_many.next += 1;
    assert!(Input::check_save_history(&too_many).is_err());

    let mut bad_span = initial.clone();
    bad_span.next += 2;
    assert!(Input::check_save_history(&bad_span).is_err());

    assert_eq!(input.to_save_history(), before);

    // `None` clears the active ring without panicking.
    input.load_save_history(None);
    assert_eq!(input.history_range(), 0..0);
}

#[test]
fn anim_and_noises_save_round_trip_and_reject_invalid() {
    // Anim mid-playthrough round-trip.
    let sheet = SpriteSheet {
        frames: (0..4).map(Sprite).collect(),
        durations_ms: vec![100, 120, 80, 150],
        tags: vec![Tag { name: "walk".into(), from: 0, to: 3, direction: AnimDirection::PingPong, repeat: 2, event: Some("step".into()) }],
        size: (16, 16),
        slices: Vec::new(),
        panels: Vec::new(),
        events: vec![(1, "foot".into())],
    };
    let mut anim = sheet.tag("walk");
    anim.tick(&sheet, 150.0);
    let anim_save = anim.to_save();
    let anim_json = serde_json::to_string(&anim_save).unwrap();
    let decoded_anim: AnimSave = serde_json::from_str(&anim_json).unwrap();
    Anim::check_save(&decoded_anim).unwrap();
    let mut restored_anim = Anim::from_save(&decoded_anim);
    assert_eq!(restored_anim.to_save(), anim_save);
    for _ in 0..8 {
        anim.tick(&sheet, 75.0);
        restored_anim.tick(&sheet, 75.0);
        assert_eq!((restored_anim.frame, restored_anim.finished()), (anim.frame, anim.finished()));
        assert_eq!(restored_anim.events(&sheet).collect::<Vec<_>>(), anim.events(&sheet).collect::<Vec<_>>());
    }

    let mut bad_anim = anim_save.clone();
    bad_anim.elapsed_ms = -1.0;
    assert!(Anim::check_save(&bad_anim).is_err());
    bad_anim.elapsed_ms = f32::NAN;
    assert!(Anim::check_save(&bad_anim).is_err());

    // Noises direct round-trip & validation.
    let mut actors_a = Actors::new(8);
    actors_a.noises.rules.falloff = 96.0;
    actors_a.noises.rules.walls = false;
    actors_a.noises.rules.rain_floor = 0.75;
    actors_a.noises.rules.materials[0].loudness = 3.25;
    assert!(actors_a.noises.make(Vec2::new(10.0, 20.0), 2.5));
    assert!(actors_a.noises.make(Vec2::new(40.0, -5.0), 1.25));

    let (ns_save, nr_save) = actors_a.noises.to_save();
    let ns_decoded: NoiseStateSave = serde_json::from_str(&serde_json::to_string(&ns_save).unwrap()).unwrap();
    let nr_decoded: NoiseRulesSave = serde_json::from_str(&serde_json::to_string(&nr_save).unwrap()).unwrap();
    Noises::check_save(&ns_decoded, &nr_decoded).unwrap();

    let mut actors_b = Actors::new(8);
    actors_b.noises.load_save(&ns_decoded, &nr_decoded);
    assert_eq!(actors_b.noises.to_save(), (ns_save.clone(), nr_save.clone()));
    assert_eq!(actors_b.noises.waiting().len(), 2);
    assert_eq!(actors_b.noises.rules.falloff, 96.0);

    // Invalid noise payloads rejected without mutating `actors_b`.
    let before = actors_b.noises.to_save();
    let mut too_many = ns_save.clone();
    too_many.waiting = vec![NoiseSave { pos: [0.0, 0.0], loudness: 1.0 }; MAX_NOISES + 1];
    assert!(Noises::check_save(&too_many, &nr_save).is_err());

    let mut nan_floor = ns_save.clone();
    nan_floor.floor = f32::NAN;
    assert!(Noises::check_save(&nan_floor, &nr_save).is_err());

    let mut bad_rules = nr_save.clone();
    bad_rules.falloff = f32::INFINITY;
    assert!(Noises::check_save(&ns_save, &bad_rules).is_err());
    assert_eq!(actors_b.noises.to_save(), before);
}

#[test]
fn actors_save_round_trips_decoupled_from_assets_and_rejects_invalid_without_mutation() {
    let mut actors = Actors::new(16);
    let enemy_bit = actors.tag("enemy");
    let boss_bit = actors.tag("boss");
    let alert_hook = actors.hook("alert");

    let a0 = actors
        .spawn(Actor {
            pos: Vec2::new(12.0, 24.0),
            vel: Vec2::new(1.5, -2.0),
            sheet: Some(SheetId(0)),
            tags: enemy_bit | boss_bit,
            light_radius: 48.0,
            light_color: Color::hex(0xffaa33),
            light_intensity: 1.8,
            senses: true,
            flammability: 0.9,
            hearing: 0.4,
            survives_level: true,
            ..Actor::at(Vec2::new(12.0, 24.0))
        })
        .unwrap();
    let a1 = actors.spawn(Actor::at(Vec2::new(40.0, 10.0))).unwrap();
    let a2 = actors.spawn(Actor { sheet: Some(SheetId(1)), tags: enemy_bit, ..Actor::at(Vec2::new(80.0, 16.0)) }).unwrap();
    // Create a free hole below high-water so free-list LIFO and generation bumping are tested.
    actors.despawn(a1);
    assert!(actors.ignite(a0, 90));
    assert!(actors.broadcast(alert_hook, &[HookArg::Number(7.5), HookArg::Vector(Vec2::new(3.0, 4.0)), HookArg::Actor(a0)]));
    actors.set_input(a2, InputTrack::new(&[InputFrame::default()]).looped(true));
    assert!(actors.noises.make(Vec2::new(5.0, 6.0), 3.0));
    actors.rain_puts_out = 0.65;
    actors.burn_look.spread_heat = 200;

    let sheet_name = |id: SheetId| match id.0 {
        0 => Some("hero"),
        1 => Some("slime"),
        _ => None,
    };
    let find_sheet = |name: &str| match name {
        "hero" => Some(SheetId(10)),
        "slime" => Some(SheetId(11)),
        _ => None,
    };

    let save = actors.to_save(sheet_name).unwrap();
    let json = serde_json::to_string(&save).unwrap();
    let decoded: ActorsSave = serde_json::from_str(&json).unwrap();

    let mut dst = Actors::new(16);
    dst.check_save(&decoded, find_sheet).unwrap();
    dst.load_save(&decoded, find_sheet);

    assert_eq!(dst.len(), 2);
    assert!(dst.alive(a0) && !dst.alive(a1) && dst.alive(a2));
    assert_eq!(dst.get(a0).unwrap().sheet, Some(SheetId(10)));
    assert_eq!(dst.get(a2).unwrap().sheet, Some(SheetId(11)));
    assert!(dst.get(a0).unwrap().survives_level);
    assert!(dst.get(a0).unwrap().burn.burning());
    assert_eq!(dst.broadcasts().len(), 1);
    assert_eq!(dst.broadcasts()[0].args(), &[HookArg::Number(7.5), HookArg::Vector(Vec2::new(3.0, 4.0)), HookArg::Actor(a0)]);
    assert!(dst.input(a2).is_some());
    assert_eq!(dst.rain_puts_out, 0.65);
    assert_eq!(dst.burn_look.spread_heat, 200);
    assert_eq!(dst.noises.waiting().len(), 1);

    // Re-capturing with the destination's sheet map produces the exact same DTO.
    let dst_sheet_name = |id: SheetId| match id.0 {
        10 => Some("hero"),
        11 => Some("slime"),
        _ => None,
    };
    assert_eq!(dst.to_save(dst_sheet_name).unwrap(), save);

    // Spawning after load reuses slot 1 (from LIFO free_used) with bumped generation!
    let mut dst_spawn = Actors::new(16);
    dst_spawn.load_save(&decoded, find_sheet);
    let reused = dst_spawn.spawn(Actor::at(Vec2::ZERO)).unwrap();
    assert_ne!(reused, a1);
    assert!(dst_spawn.alive(reused) && !dst_spawn.alive(a1));
    assert_eq!(dst_spawn.to_save(dst_sheet_name).unwrap().slots.len(), save.slots.len(), "spawn reused freed slot below high-water");

    // Invalid payloads are rejected by `check_save` with zero mutation of `dst`.
    let before = dst.to_save(dst_sheet_name).unwrap();

    // 1. Capacity exceeded
    let small = Actors::new(1);
    assert!(small.check_save(&save, find_sheet).is_err());

    // 2. Missing sprite sheet
    assert!(dst.check_save(&save, |name| (name == "hero").then_some(SheetId(10))).is_err());

    // 3. Too many tags (> 32)
    let mut too_many_tags = save.clone();
    too_many_tags.tag_names = (0..33).map(|i| format!("t{i}")).collect();
    assert!(dst.check_save(&too_many_tags, find_sheet).is_err());

    // 4. Corrupt free list (out of range, duplicate, living slot, missing empty slot)
    let mut bad_free = save.clone();
    bad_free.free_used.push(99);
    assert!(dst.check_save(&bad_free, find_sheet).is_err());
    bad_free.free_used = vec![1, 1];
    assert!(dst.check_save(&bad_free, find_sheet).is_err());
    bad_free.free_used = vec![0];
    assert!(dst.check_save(&bad_free, find_sheet).is_err());
    bad_free.free_used.clear();
    assert!(dst.check_save(&bad_free, find_sheet).is_err());

    // 5. Queue limits
    let mut bad_bc = save.clone();
    bad_bc.broadcasts = vec![BroadcastSave { hook: "x".into(), args: Vec::new() }; MAX_BROADCASTS + 1];
    assert!(dst.check_save(&bad_bc, find_sheet).is_err());

    let mut bad_args = save.clone();
    bad_args.broadcasts = vec![BroadcastSave { hook: "x".into(), args: vec![HookArg::Number(1.0); Broadcast::MAX_ARGS + 1].into_iter().map(|_| voidlith::save::HookArgSave::Number(1.0)).collect() }];
    assert!(dst.check_save(&bad_args, find_sheet).is_err());

    let mut bad_sensed = save.clone();
    bad_sensed.sensed = vec![voidlith::save::SensedEventSave { actor: (0, 0), what: voidlith::save::SensedSave::Ignited }; MAX_SENSED + 1];
    assert!(dst.check_save(&bad_sensed, find_sheet).is_err());

    let mut bad_splashes = save.clone();
    bad_splashes.splashes = vec![voidlith::save::SplashSave { actor: (0, 0), entered: true, pos: [0.0, 0.0], vel: [0.0, 0.0], liquid: 1 }; MAX_SPLASHES + 1];
    assert!(dst.check_save(&bad_splashes, find_sheet).is_err());

    let mut bad_echoes = save.clone();
    bad_echoes.echoes = vec![save.echoes[0].clone(); MAX_ECHOES + 1];
    assert!(dst.check_save(&bad_echoes, find_sheet).is_err());

    // 6. Invalid anim inside actor
    let mut bad_anim = save.clone();
    bad_anim.slots[0].1.as_mut().unwrap().anim.elapsed_ms = -5.0;
    assert!(dst.check_save(&bad_anim, find_sheet).is_err());

    // Verify zero mutation on `dst` after all failed checks.
    assert_eq!(dst.to_save(dst_sheet_name).unwrap(), before);
    let _ = (PutOut::Time, Sensed::Ignited);
}

#[test]
fn fx_pool_save_round_trips_and_rejects_invalid_without_mutation() {
    let mut fx = FxPool::new();
    fx.shockwave(Vec2::new(8.0, 16.0), 30.0, 4.0, 15);
    fx.flash(Vec2::new(20.0, 24.0), 40.0, Color::hex(0x88ccff), 1.5, 10);
    fx.spawn(Shake::new(tween(3.0, 0.0, 12).ease(Ease::OutBack))).unscaled();
    let mut burst = Burst::new(Vec2::new(4.0, 5.0), 6);
    burst.shape = BurstShape::Cone { angle: 0.5, spread: 0.25 };
    fx.spawn(BurstFx::new(Vec2::new(4.0, 5.0), burst).every_ticks(3).duration(9));
    assert!(fx.push_prim(ScriptPrim {
        kind: ScriptPrimKind::Line,
        a: Vec2::new(1.0, 2.0),
        b: Vec2::new(10.0, 12.0),
        width: 2.0,
        color: Color::hex(0xff4488),
        layer: 120,
        emissive: 0.4,
        gloss: 0.2,
        opacity: 0.9,
        unlit: true,
        casts_shadow: false,
        age: 0,
        duration: 4,
    }));
    fx.transition(Transition::wipe(8, Wipe::Dither).hold(3).and_fade()).unscaled();

    let save = fx.to_save(|_| None);
    let json = serde_json::to_string(&save).unwrap();
    let decoded: FxSave = serde_json::from_str(&json).unwrap();
    FxPool::check_save(&decoded, SpriteRefSave::by_id).unwrap();

    let mut dst = FxPool::new();
    dst.load_save(&decoded, SpriteRefSave::by_id);
    assert_eq!(dst.to_save(|_| None), save);
    assert_eq!(dst.active(), 4);
    assert_eq!(dst.active_prims(), 1);
    assert!(dst.transition_running());

    // Invalid payloads rejected without mutating `dst`.
    let before = dst.to_save(|_| None);
    let mut too_many_prims = save.clone();
    too_many_prims.prims = vec![save.prims[0].clone(); MAX_SCRIPT_PRIMS + 1];
    assert!(FxPool::check_save(&too_many_prims, SpriteRefSave::by_id).is_err());

    let mut bad_fresh = save.clone();
    bad_fresh.fresh_prims = bad_fresh.prims.len() + 1;
    assert!(FxPool::check_save(&bad_fresh, SpriteRefSave::by_id).is_err());

    let mut too_many_bursts = save.clone();
    too_many_bursts.pending_bursts = vec![save.pending_bursts[0].clone(); MAX_BURSTS + 1];
    assert!(FxPool::check_save(&too_many_bursts, SpriteRefSave::by_id).is_err());

    let mut too_many_fx = save.clone();
    too_many_fx.items = vec![save.items[0].clone(); EFFECTS_PER_CLOCK + 1];
    for item in &mut too_many_fx.items {
        item.unscaled = true;
    }
    assert!(FxPool::check_save(&too_many_fx, SpriteRefSave::by_id).is_err());
    assert_eq!(dst.to_save(|_| None), before);
}

#[test]
fn lights_save_round_trips_and_rejects_invalid_without_mutation() {
    let mut lights = Lights::default();
    let p = lights.place(Light::point(Vec2::new(10.0, 20.0), 48.0).color(Color::hex(0xffddaa)).intensity(1.4).shadow(Shadow::Soft(6.0))).unwrap();
    let s = lights
        .place(Light::spot(Vec2::new(30.0, 40.0), 64.0, Vec2::X, 0.4).shadow(Shadow::Hard).volumetric(0.8).cookie(Sprite(7)))
        .unwrap();
    let d = lights.place(Light::directional(Vec2::new(0.2, 0.9)).color(Color::WHITE).intensity(0.75).shadow(Shadow::None)).unwrap();
    assert!(lights.remove(s));

    let save = lights.to_save();
    let json = serde_json::to_string(&save).unwrap();
    let decoded: LightsSave = serde_json::from_str(&json).unwrap();
    Lights::check_save(&decoded).unwrap();

    let mut dst = Lights::default();
    dst.load_save(&decoded);
    assert_eq!(dst.to_save(), save);
    assert_eq!(dst.len(), 2);
    assert!(dst.get(p).is_some() && dst.get(s).is_none() && dst.get(d).is_some());
    assert!(matches!(dst.get(d).unwrap().kind, LightKind::Directional { .. }));

    // Reuses freed slot 1 with incremented generation.
    let mut dst_reuse = Lights::default();
    dst_reuse.load_save(&decoded);
    let reused = dst_reuse.place(Light::point(Vec2::ZERO, 12.0)).unwrap();
    assert_ne!(reused, s);

    // Invalid payloads rejected without mutating `dst`.
    let before = dst.to_save();
    let mut too_many = save.clone();
    too_many.slots = vec![save.slots[0].clone(); MAX_PLACED_LIGHTS + 1];
    too_many.free.clear();
    assert!(Lights::check_save(&too_many).is_err());

    let mut bad_free = save.clone();
    bad_free.free = vec![99];
    assert!(Lights::check_save(&bad_free).is_err());
    bad_free.free = vec![1, 1];
    assert!(Lights::check_save(&bad_free).is_err());
    bad_free.free = vec![0];
    assert!(Lights::check_save(&bad_free).is_err());
    bad_free.free.clear();
    assert!(Lights::check_save(&bad_free).is_err());
    assert_eq!(dst.to_save(), before);
}

#[test]
fn weather_save_round_trips_deterministically_and_rejects_invalid_without_mutation() {
    let mut src = WeatherSim::new(42);
    src.set_climate(Climate::temperate());
    src.set_day(0.35, 3600);
    src.set_focus(Vec2::new(120.0, 80.0));
    src.rainfall.max_rain_cells = 777;
    src.strikes.heat = 210;
    src.force(WeatherState::Storm, 20);
    for _ in 0..30 {
        src.step(60);
    }
    src.strike(Vec2::new(140.0, 80.0));

    let save = src.to_save();
    let json = serde_json::to_string(&save).unwrap();
    let decoded: WeatherSave = serde_json::from_str(&json).unwrap();
    WeatherSim::check_save(&decoded).unwrap();

    let mut dst = WeatherSim::new(999);
    dst.load_save(&decoded);
    assert_eq!(dst.to_save(), save);
    assert!(dst.is_on());
    assert_eq!(dst.state(), src.state());
    assert_eq!(dst.readings(), src.readings());
    assert_eq!(dst.temperature(), src.temperature());
    assert_eq!(dst.time_of_day(), src.time_of_day());
    assert_eq!(dst.focus(), Vec2::new(120.0, 80.0));
    assert_eq!(dst.rainfall.max_rain_cells, 777);
    assert_eq!(dst.strikes.heat, 210);

    // Stepping both further produces bit-identical deterministic evolution.
    for _ in 0..60 {
        src.step(60);
        dst.step(60);
        assert_eq!(dst.readings(), src.readings());
        assert_eq!(dst.state(), src.state());
        assert_eq!(dst.temperature(), src.temperature());
        assert_eq!(dst.events(), src.events());
    }

    // Invalid payloads rejected without mutating `dst`.
    let before = dst.to_save();
    let mut bad_state = save.clone();
    bad_state.core.state = 99;
    assert!(WeatherSim::check_save(&bad_state).is_err());

    let mut bad_ticks = save.clone();
    bad_ticks.core.climate.states[0].min_ticks = 500;
    bad_ticks.core.climate.states[0].max_ticks = 100;
    assert!(WeatherSim::check_save(&bad_ticks).is_err());
    assert_eq!(dst.to_save(), before);
}

#[cfg(feature = "lua")]
#[test]
fn scripts_save_round_trips_actors_and_solids_without_gpu_and_rejects_invalid() {
    use voidlith::assets::Assets;
    use voidlith::audio::Audio;
    use voidlith::engine::tuning::Tuning;
    use voidlith::engine::world_ctx::WorldCtx;
    use voidlith::script::{ScriptSolidSave, Scripts, ScriptsSave};
    use voidlith::sim::SimState;
    use voidlith::world::tilemap::Prop;

    let actor_src = "return {
        spawn = function(self)
            self.vars.hp = 42
            self.vars.ready = true
            self.vars.offset = vec2(1, 2)
        end,
        update = function(self)
            self.vars.hp = self.vars.hp + 1
            self.pos = vec2(self.vars.hp, self.pos.y)
        end,
    }";
    let solid_src = "return {
        update = function(self)
            self.vel = vec2(self.props.speed or 0, 0)
        end,
    }";

    let mut sim = SimState::new(60, 7, 16);
    let mut scripts = Scripts::new(16).expect("Lua host");
    scripts.load_source("runner", actor_src).unwrap();
    scripts.load_source("lift", solid_src).unwrap();

    let actor_id = sim.actors.spawn(Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(5.0, 10.0)) }).unwrap();
    let solid_id = sim.world.solids.add_box(IVec2::new(10, 20), UVec2::new(8, 4)).unwrap();

    let assets = Assets::default();
    let mut input = Input::default();
    let mut audio = Audio::silent();
    let mut tuning = Tuning::default();

    {
        let mut wctx = WorldCtx { sim: &mut sim, gfx: None, assets: &assets, input: &mut input, audio: &mut audio, tuning: &mut tuning };
        scripts.attach(&mut wctx, actor_id, "runner");
        scripts.attach_solid(&mut wctx, solid_id, "lift", &[("speed".into(), Prop::Number(2.0)), ("label".into(), Prop::Text("A".into()))]);
        scripts.tick(&mut wctx);
    }
    assert!(scripts.take_errors().is_empty());

    let save = scripts.to_save(&sim.actors, &sim.world.solids).unwrap().expect("script state in use");
    let json = serde_json::to_string(&save).unwrap();
    let decoded: ScriptsSave = serde_json::from_str(&json).unwrap();

    // Restore into a fresh pure-CPU SimState + Scripts with the same loaded behaviours.
    let mut dst = SimState::new(60, 7, 16);
    let mut dst_scripts = Scripts::new(16).expect("Lua host");
    dst_scripts.load_source("runner", actor_src).unwrap();
    dst_scripts.load_source("lift", solid_src).unwrap();

    dst_scripts.check_save(Some(&decoded), 16).unwrap();
    let actors_save = sim.actors.to_save(|_| None).unwrap();
    let prepared = dst_scripts.prepare_load(Some(&decoded), actors_save.slots.len()).unwrap();
    let dst_solid = dst.world.solids.add_box(IVec2::new(10, 20), UVec2::new(8, 4)).unwrap();
    assert_eq!(dst_solid, solid_id);
    dst.actors.load_save(&actors_save, |_| None);
    dst_scripts.commit_load(&dst.actors, prepared.as_deref(), 0);
    dst_scripts.restore_solids(&decoded.solids);

    assert_eq!(dst_scripts.to_save(&dst.actors, &dst.world.solids).unwrap(), Some(save.clone()));

    // Stepping both restored and original produces identical actor positions!
    {
        let mut wctx = WorldCtx { sim: &mut sim, gfx: None, assets: &assets, input: &mut input, audio: &mut audio, tuning: &mut tuning };
        scripts.tick(&mut wctx);
    }
    {
        let mut wctx = WorldCtx { sim: &mut dst, gfx: None, assets: &assets, input: &mut input, audio: &mut audio, tuning: &mut tuning };
        dst_scripts.tick(&mut wctx);
    }
    assert_eq!(dst.actors.get(actor_id).unwrap().pos, sim.actors.get(actor_id).unwrap().pos);
    assert!(dst_scripts.take_errors().is_empty());

    // Invalid payloads rejected by `check_save` without mutating `dst_scripts`.
    let before = dst_scripts.to_save(&dst.actors, &dst.world.solids).unwrap();

    let mut missing_beh = save.clone();
    missing_beh.actors[0].behaviour = "does_not_exist".into();
    assert!(dst_scripts.check_save(Some(&missing_beh), 16).is_err());

    let mut bad_slot = save.clone();
    bad_slot.actors[0].slot = 16;
    assert!(dst_scripts.check_save(Some(&bad_slot), 16).is_err());

    let mut bad_solid = save.clone();
    bad_solid.solids = vec![ScriptSolidSave { slot: u32::from(u16::MAX) + 1, generation: 0, behaviour: "lift".into(), broken: false, props: Vec::new() }];
    assert!(dst_scripts.check_save(Some(&bad_solid), 16).is_err());

    let mut missing_solid_beh = save.clone();
    missing_solid_beh.solids[0].behaviour = "no_such_solid".into();
    assert!(dst_scripts.check_save(Some(&missing_solid_beh), 16).is_err());

    assert_eq!(dst_scripts.to_save(&dst.actors, &dst.world.solids).unwrap(), before);
}
