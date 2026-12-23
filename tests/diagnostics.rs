//! Unified engine diagnostics (`DiagnosticReport`, `Engine::diagnostics`, `Engine::all_errors`,
//! `Engine::assert_no_errors`) and structured scene summary (`SceneSummary`, `CameraSummary`,
//! `ActorSummary`, `SolidSummary`, `Engine::scene_summary`) integration tests.

use voidlith::assets::{AnimDirection, SpriteSheet, Tag};
use voidlith::engine::{ActorSummary, CameraSummary, DiagnosticReport, SceneSummary, SolidSummary};
use voidlith::engine::foresight::{Action, Playback};
use voidlith::gfx::custom::Stage;
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::world::tilemap::{MapObject, Prop};

#[derive(Clone, Default)]
struct DiagGame {
    trigger_foresight_unheld: bool,
    camera: Vec2,
    frame_lights: Vec<Vec2>,
}

fn noop_action(_world: &mut World, _value: &i32, _tuning: &voidlith::engine::tuning::Tuning) {}

impl Game for DiagGame {
    fn update(&mut self, ctx: &mut Ctx) {
        if self.trigger_foresight_unheld {
            let action: Action<i32> = noop_action;
            ctx.foresee(action, 1, Playback::default());
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(self.camera);
        for &pos in &self.frame_lights {
            frame.light(Light::point(pos, 48.0).color(Color::WHITE).intensity(1.0));
        }
    }
}

fn test_cfg() -> Config {
    let mut cfg = Config::new("diagnostics-test").virtual_size(160, 90);
    cfg.audio = false;
    cfg.gfx = GfxConfig::compact();
    cfg.gfx.virtual_size = (160, 90);
    cfg
}

#[test]
fn unified_diagnostics_aggregates_all_sinks_non_destructively() {
    let mut h = HeadlessGame::new(&test_cfg(), 1, |_| DiagGame::default()).unwrap();

    // Clean initial state.
    let clean: DiagnosticReport = h.engine.diagnostics();
    assert!(clean.is_empty());
    assert_eq!(clean.total_errors(), 0);
    assert!(h.engine.all_errors().is_empty());
    assert!(h.engine.assert_no_errors().is_ok());
    assert_eq!(clean.to_string(), "Diagnostics: 0 errors");

    let clean_json = clean.to_json().expect("clean report JSON");
    assert!(clean_json.contains("\"asset_errors\": []"));

    // 1. Asset error sink (missing sheet on spawn_object).
    let bad_obj = MapObject {
        id: 11,
        name: "bad_spawn".into(),
        class: "spawn".into(),
        layer: 10,
        props: vec![("sheet".into(), Prop::Text("missing_sheet_199".into()))],
        ..Default::default()
    };
    let _ = h.engine.ctx().spawn_object(&bad_obj);

    // 2. Script error sink (unknown Lua behaviour).
    let _ = h.engine.ctx().spawn_scripted("missing_behaviour_199", Actor::at(Vec2::new(8.0, 8.0)));

    // 3. Tuning error sink (register as number then ask as bool).
    let _ = h.engine.tuning.tune("hero.speed", 2.0, 0.0..=10.0);
    let _ = h.engine.tuning.tune_bool("hero.speed", false);

    // 4. Shader error sink (invalid WGSL custom pass).
    let _ = h.engine.renderer.custom_pass_wgsl("broken_199.wgsl", "this is not valid wgsl !!!", Stage::AfterQuantize, &[]);

    // 5. Foresight error (ask while world is not held).
    h.engine.game.trigger_foresight_unheld = true;
    h.step();
    h.engine.game.trigger_foresight_unheld = false;

    let report = h.engine.diagnostics();
    assert!(!report.is_empty());
    assert_eq!(report.asset_errors.len(), 1, "asset_errors: {:?}", report.asset_errors);
    assert_eq!(report.script_errors.len(), 1, "script_errors: {:?}", report.script_errors);
    assert_eq!(report.tuning_errors.len(), 1, "tuning_errors: {:?}", report.tuning_errors);
    assert_eq!(report.shader_errors.len(), 1, "shader_errors: {:?}", report.shader_errors);
    assert!(report.foresight_error.is_some(), "expected foresight error");
    assert_eq!(report.total_errors(), 5);

    let all = h.engine.all_errors();
    assert_eq!(all.len(), 5);
    assert!(all.iter().any(|e| e.starts_with("[asset] ") && e.contains("missing_sheet_199")));
    assert!(all.iter().any(|e| e.starts_with("[script] ") && e.contains("missing_behaviour_199")));
    assert!(all.iter().any(|e| e.starts_with("[tuning] ") && e.contains("hero.speed")));
    assert!(all.iter().any(|e| e.starts_with("[shader] ")));
    assert!(all.iter().any(|e| e.starts_with("[foresight] ")));

    let err_msg = h.engine.assert_no_errors().expect_err("expected assert_no_errors failure");
    assert!(err_msg.contains("5 errors"), "unexpected assert_no_errors output: {err_msg}");
    assert!(err_msg.contains("missing_sheet_199"));
    assert!(err_msg.contains("missing_behaviour_199"));
    assert!(err_msg.contains("hero.speed"));
    assert!(err_msg.contains("[shader]"));
    assert!(err_msg.contains("[foresight]"));

    // JSON serialization round-trips all sinks.
    let json = report.to_json().expect("report JSON");
    let parsed: DiagnosticReport = serde_json::from_str(&json).expect("deserialize DiagnosticReport");
    assert_eq!(parsed, report);

    // Non-destructive guarantee: calling diagnostics/all_errors/assert_no_errors must NOT drain any sink.
    assert_eq!(h.engine.assets.errors().len(), 1);
    assert_eq!(h.engine.scripts.errors().len(), 1);
    assert_eq!(h.engine.tuning.errors().len(), 1);
    assert_eq!(h.engine.renderer.shader_errors().len(), 1);
    assert!(h.engine.foresight_error().is_some());

    // Calling again still reports the exact same 5 errors.
    assert_eq!(h.engine.diagnostics(), report);

    // Underlying take_errors() queues still deliver their errors to callers that drain them.
    assert_eq!(h.engine.assets.take_errors().len(), 1);
    assert_eq!(h.engine.scripts.take_errors().len(), 1);
    assert_eq!(h.engine.renderer.take_shader_errors().len(), 1);
    h.engine.tuning.clear_errors();
    assert_eq!(h.engine.diagnostics().total_errors(), 1, "only foresight error remains");
}

#[test]
fn scene_summary_reports_ticks_camera_actors_solids_lights_errors_and_hash() {
    let mut h = HeadlessGame::new(&test_cfg(), 2, |ctx| {
        let sheet = SpriteSheet {
            frames: vec![Sprite::WHITE; 4],
            durations_ms: vec![100; 4],
            tags: vec![
                Tag { name: "idle".into(), from: 0, to: 1, direction: AnimDirection::Forward, repeat: 0, event: None },
                Tag { name: "run".into(), from: 2, to: 3, direction: AnimDirection::Forward, repeat: 0, event: None },
            ],
            size: (8, 8),
            ..Default::default()
        };
        let sheet_id = ctx.assets.add_sheet("hero", sheet);
        let player_tag = ctx.actors.tag("player");
        let hero_tag = ctx.actors.tag("hero");
        let anim = ctx.assets.sheet(sheet_id).tag("run");
        let _hero = ctx
            .actors
            .spawn(Actor {
                pos: Vec2::new(24.0, 48.0),
                vel: Vec2::new(1.5, 0.0),
                gravity: 0.0,
                collides: false,
                sheet: Some(sheet_id),
                anim,
                tags: player_tag | hero_tag,
                light_radius: 32.0,
                light_intensity: 1.0,
                ..Actor::at(Vec2::new(24.0, 48.0))
            })
            .expect("spawn hero");

        let solid = ctx.world.solids.add_box(IVec2::new(10, 20), UVec2::new(16, 8)).expect("add moving solid");
        ctx.world.solids.set_velocity(solid, Vec2::new(1.0, 0.0));

        let _ = ctx.lights.place(Light::point(Vec2::new(80.0, 40.0), 64.0).intensity(1.0));

        DiagGame {
            trigger_foresight_unheld: false,
            camera: Vec2::new(64.0, 32.0),
            frame_lights: vec![Vec2::new(12.0, 12.0)],
        }
    })
    .unwrap();

    // Inject one tuning error so error_count > 0.
    let _ = h.engine.tuning.tune("jump", 5.0, 0.0..=10.0);
    let _ = h.engine.tuning.tune_bool("jump", true);

    // Pre-step summary: placed light + actor carried light = 2 lights, tick = 0.
    let before: SceneSummary = h.engine.scene_summary();
    assert_eq!(before.tick, 0);
    assert_eq!(before.played_ticks, 0);
    assert_eq!(before.level, None);
    assert_eq!(before.light_count, 2);
    assert_eq!(before.error_count, 1);
    assert_eq!(before.state_hash, h.engine.state_hash());

    // Step 4 ticks; actor moves +6.0 on x, Moving Solid moves +4 on x, frame light renders.
    for _ in 0..4 {
        h.step();
    }

    let summary = h.engine.scene_summary();
    assert_eq!(summary.tick, 4);
    assert_eq!(summary.played_ticks, 4);
    assert_eq!(summary.level, None);
    assert_eq!(
        summary.camera,
        CameraSummary { center: [64.0, 32.0], viewport: [160.0, 90.0], zoom: 2.0 }
    );
    assert_eq!(summary.actors.len(), 1);
    assert_eq!(
        summary.actors[0],
        ActorSummary {
            id: 0,
            pos: [30.0, 48.0],
            vel: [1.5, 0.0],
            active_tag: Some("run".into()),
            tags: vec!["player".into(), "hero".into()],
        }
    );
    assert_eq!(summary.solids.len(), 1);
    assert_eq!(
        summary.solids[0],
        SolidSummary {
            id: 0,
            pos: [14, 20],
            size: [16, 8],
            vel: [1.0, 0.0],
            fragment: false,
        }
    );
    // 1 placed light + 1 carried actor light + 1 frame.light = 3 active lights.
    assert_eq!(summary.light_count, 3);
    assert_eq!(summary.error_count, 1);
    assert_eq!(summary.state_hash, h.engine.state_hash());
    assert_ne!(summary.state_hash, before.state_hash);

    // Human-readable Display formatting includes key scene facts.
    let text = summary.to_string();
    assert!(text.contains("tick 4"), "text: {text}");
    assert!(text.contains("played 4"), "text: {text}");
    assert!(text.contains("64.0"), "text: {text}");
    assert!(text.contains("160x90"), "text: {text}");
    assert!(text.contains("run"), "text: {text}");
    assert!(text.contains("player"), "text: {text}");
    assert!(text.contains("lights: 3"), "text: {text}");
    assert!(text.contains("errors: 1"), "text: {text}");

    // JSON round-trip.
    let json = summary.to_json().expect("SceneSummary JSON");
    let parsed: SceneSummary = serde_json::from_str(&json).expect("deserialize SceneSummary");
    assert_eq!(parsed, summary);
}

#[test]
fn scene_summary_reports_active_level_name_and_spawned_entities() {
    let mut cfg = test_cfg().rewind_ticks(30);
    cfg.gfx.virtual_size = (160, 90);
    let mut h = HeadlessGame::new(&cfg, 1, |_| DiagGame { camera: Vec2::new(64.0, 48.0), ..Default::default() }).unwrap();
    assert_eq!(h.engine.scene_summary().level, None);

    h.engine.enter_level("tests/assets/tiled/levels/cave.tmj", "start").expect("enter cave level");
    for _ in 0..5 {
        h.step();
    }

    let summary = h.engine.scene_summary();
    assert_eq!(summary.level.as_deref(), Some("tests/assets/tiled/levels/cave.tmj"));
    assert_eq!(summary.tick, 5);
    assert_eq!(summary.played_ticks, 5);
    assert_eq!(summary.actors.len(), 2, "cave.tmj spawns slime and bat");
    assert!(summary.actors.iter().all(|a| a.tags == vec!["enemy".to_string()]));
    assert_eq!(summary.light_count, 1, "cave.tmj lamp light in view");
    assert_eq!(summary.state_hash, h.engine.state_hash());
    assert!(summary.to_string().contains("tests/assets/tiled/levels/cave.tmj"));

    // Rewinding 3 ticks from tick 5 restores tick 2 and then steps once to tick 3, while `played_ticks` keeps climbing.
    h.engine.time.rewind(3);
    h.step();
    let rewound = h.engine.scene_summary();
    assert_eq!(rewound.tick, 3);
    assert_eq!(rewound.played_ticks, 6);
    assert_eq!(rewound.state_hash, h.engine.state_hash());
}
