//! Pure-CPU tests verifying the curated `prelude`, grouped top-level module hierarchy,
//! deletion of shallow shims, and canonical subsystem access to internal limits/constants.

use std::any::TypeId;
use std::path::Path;

#[test]
fn curated_prelude_exports_everyday_game_author_types() {
    use voidlith::prelude::*;

    // Everyday types resolve directly from `voidlith::prelude::*`.
    let _cfg = Config::new("prelude-test");
    let _color = Color::WHITE;
    let _v2 = Vec2::ZERO;
    let _iv2 = IVec2::ZERO;
    let _uv2 = UVec2::ZERO;
    let _cam = Camera::new(Vec2::new(320.0, 180.0), Vec2::ZERO);
    let _gfx = GfxConfig::default();
    let _light = Light::point(Vec2::ZERO, 32.0);
    let _settings = Settings::default();
    let _shadow = Shadow::None;
    let _sprite = Sprite::WHITE;
    #[cfg(feature = "sim-world")]
    let _mat = Material::Rock;
    #[cfg(feature = "sim-world")]
    let _world = World::new();
    #[cfg(feature = "sim-actors")]
    let _actor = Actor::at(Vec2::ZERO);
    let _rng = Rng::new(1);
    let _pivot = Pivot::Center;
    let _input = Input::default();
    let _key = Key::Space;
    let _mouse = MouseButton::Left;

    // Trait & handle types present in prelude.
    #[cfg(feature = "sim-actors")]
    let _ = TypeId::of::<ActorId>();
    let _ = TypeId::of::<Frame>();
    let _ = TypeId::of::<Impact>();
    #[cfg(feature = "tiled")]
    let _ = TypeId::of::<Level>();
    #[cfg(feature = "sim-world")]
    let _ = TypeId::of::<MovingSolid>();
    let _ = TypeId::of::<Palette>();
    let _ = TypeId::of::<Renderer>();
    let _ = TypeId::of::<SheetId>();
    #[cfg(feature = "sim-world")]
    let _ = TypeId::of::<SolidId>();
    let _ = TypeId::of::<Sound>();
    #[cfg(feature = "sim-world")]
    let _ = TypeId::of::<Terrain>();
    #[cfg(feature = "sim-world")]
    let _ = TypeId::of::<Tilemap>();
    let _ = TypeId::of::<Time>();

    fn _assert_game_and_ctx<G: Game>(_: &mut Ctx<'_>, _: Play) {}
}

#[test]
fn curated_prelude_has_concise_size_and_zero_limit_or_tuning_constants() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let facade_rs = std::fs::read_to_string(root.join("src/lib.rs")).unwrap();
    assert!(facade_rs.contains("pub use voidlith_internal::*;"), "root src/lib.rs must re-export voidlith_internal::*");
    assert!(
        facade_rs.contains("#[cfg(feature = \"dynamic-linking\")]\n#[allow(unused_imports)]\nuse voidlith_dylib;"),
        "root src/lib.rs must force-link voidlith_dylib only behind dynamic-linking"
    );

    let lib_rs = std::fs::read_to_string(root.join("crates/voidlith-internal/src/lib.rs")).unwrap();

    // Extract the `pub mod prelude { ... }` block.
    let start = lib_rs.find("pub mod prelude {").expect("pub mod prelude block");
    let rest = &lib_rs[start..];
    let body_start = rest.find('{').unwrap() + 1;
    let body_end = rest.find("\n}").unwrap();
    let body = &rest[body_start..body_end];

    let mut exported = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("pub use ") {
            continue;
        }
        let stmt = trimmed.trim_start_matches("pub use ").trim_end_matches(';').trim();
        if let Some(brace_start) = stmt.find('{') {
            let brace_end = stmt.rfind('}').unwrap();
            for item in stmt[brace_start + 1..brace_end].split(',') {
                let name = item.trim();
                if !name.is_empty() {
                    exported.push(name.to_string());
                }
            }
        } else if let Some(last) = stmt.rsplit("::").next() {
            exported.push(last.trim().to_string());
        }
    }

    assert!(
        (25..=36).contains(&exported.len()),
        "expected curated prelude to contain 25..=36 items, found {}: {exported:?}",
        exported.len()
    );
    for name in &exported {
        assert!(!name.starts_with("MAX_"), "prelude must not export limit constant `{name}`");
        let is_all_caps = name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        assert!(!is_all_caps, "prelude must not export tuning/limit constant `{name}`");
    }
}

#[test]
fn top_level_modules_are_grouped_and_shallow_shims_are_deleted() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let internal = root.join("crates/voidlith-internal");
    assert!(!root.join("src/timecontrol.rs").exists(), "shallow timecontrol.rs shim must be deleted");
    assert!(!internal.join("src/timecontrol.rs").exists(), "shallow timecontrol.rs shim must be deleted");

    let gfx_rs = std::fs::read_to_string(internal.join("src/gfx.rs")).unwrap();
    assert!(!gfx_rs.contains("pub use voidlith_gfx::*;"), "voidlith-internal/src/gfx.rs must not wildcard-re-export voidlith_gfx");
    for dup in ["cycles", "weather_look"] {
        assert!(
            !gfx_rs.lines().any(|l| !l.trim_start().starts_with("//") && l.contains(dup)),
            "voidlith::gfx must not re-export `{dup}` (canonical path is voidlith::world::{dup})"
        );
    }

    let save_mod_rs = std::fs::read_to_string(internal.join("src/save/mod.rs")).unwrap();
    assert!(!save_mod_rs.contains("pub mod fragments"), "shallow save::fragments compatibility shim must be deleted");

    let lib_rs = std::fs::read_to_string(internal.join("src/lib.rs")).unwrap();
    let mut top_mods = Vec::new();
    let mut root_uses = Vec::new();
    for line in lib_rs.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("pub mod ") {
            let name = rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap();
            if name != "prelude" {
                top_mods.push(name.to_string());
            }
        } else if trimmed.starts_with("pub use ") && !line.starts_with(' ') {
            root_uses.push(trimmed.to_string());
        }
    }

    assert_eq!(
        top_mods,
        vec!["assets", "audio", "engine", "gfx", "headless", "input", "save", "script", "sim", "tiled", "world"],
        "unexpected top-level public module list"
    );
    assert_eq!(
        root_uses,
        vec!["pub use engine::run;", "pub use user_dir::{UserFiles, user_dir};"],
        "only `engine::run` and the player's folder (`user_dir`, `UserFiles`) should be re-exported at crate root"
    );
}

#[test]
fn internal_limits_and_tuning_constants_are_reachable_under_canonical_subsystems() {
    // World & terrain constants
    #[cfg(feature = "sim-world")]
    {
        assert!(voidlith::world::paths::MAX_SEARCH_CELLS > 0);
        assert!(voidlith::world::paths::MAX_WAYPOINTS > 0);
        assert!(voidlith::world::paths::FLOW_RADIUS > 0);
        assert!(voidlith::world::solids::MAX_SHAPE_WORDS > 0);
        assert!(voidlith::world::solids::MAX_MOVING_SOLIDS > 0);
        assert!(voidlith::world::walk::WALK_REGION > 0);
        assert!(voidlith::world::walk::WALK_CELL > 0);
        assert!(voidlith::world::fields::MAX_HEAT_FLOW > 0);
        assert!(voidlith::world::sky::MAX_EAVES > 0);
        assert!(voidlith::world::thrown::MAX_THROWN > 0);
        assert!(voidlith::world::waves::MAX_WAVES > 0);
    }
    #[cfg(feature = "sim-weather")]
    {
        assert!(voidlith::world::weather_look::BREEZE > 0.0);
        assert!(voidlith::world::weather_look::MAX_EFFECTS > 0);
    }
    #[cfg(feature = "tiled")]
    assert_eq!(voidlith::world::SOLID_CLASS, "solid");
    assert_eq!(voidlith::assets::NO_TAG, u16::MAX);

    // Sim constants
    #[cfg(feature = "sim-weather")]
    {
        assert!(voidlith::sim::weather::GROUND_SHARE > 0.0);
        assert!(voidlith::sim::weather::GUST_SPEED > 0.0);
        assert!(voidlith::sim::weather::SHELTER > 0);
    }
    #[cfg(feature = "sim-actors")]
    {
        assert!(voidlith::sim::actors::MAX_SENSED > 0);
        assert!(voidlith::sim::noise::DEFAULT_HEARING > 0.0);
    }
    assert!(voidlith::sim::bubbles::MAX_BUBBLES > 0);
    assert!(voidlith::sim::lights::MAX_PLACED_LIGHTS > 0);
    assert!(voidlith::sim::fx::MAX_SCRIPT_PRIMS > 0);
    assert!(voidlith::sim::FOG_MAP_SIZE > 0);
    assert!(voidlith::sim::MAX_PUSHES > 0);

    // Gfx constants
    assert_eq!(voidlith::gfx::raster::RASTER_ROW_IDENTITY_Y, -1.0);
    assert!(voidlith::gfx::fog::MAX_FOG_VIEWERS > 0);
    assert!(voidlith::gfx::frame::MAX_UI_CLIPS > 0);
    assert!(voidlith::gfx::frame::MAX_UI_CLIP_DEPTH > 0);
    assert!(voidlith::gfx::menu::MAX_MENU_ITEMS > 0);
    assert_eq!(voidlith::input::UI_ACCEPT, "ui_accept");
    assert_eq!(voidlith::input::UI_BACK, "ui_back");
    assert!(voidlith::gfx::particles::MAX_BURSTS > 0);
    assert!(voidlith::gfx::rich_text::MAX_TEXT_ICONS > 0);
    assert!(voidlith::gfx::batch::MAX_BATCHES > 0);
    assert!(voidlith::gfx::custom::MAX_CUSTOM_PASSES > 0);
    assert!(voidlith::gfx::custom_material::MAX_MATERIALS > 0);

    // Engine, save, audio, input, assets, tiled, script, headless
    #[cfg(feature = "rewind")]
    assert!(!voidlith::engine::timeline::DEBUG_SPEEDS.is_empty());
    assert!(voidlith::engine::tuning::MAX_TUNED > 0);
    #[cfg(feature = "save")]
    assert!(voidlith::save::SAVE_FORMAT_VERSION >= voidlith::save::OLDEST_SAVE_FORMAT_VERSION);
    #[cfg(feature = "sim-world")]
    assert!(voidlith::audio::MATERIAL_VOICES > 0);

    #[cfg(feature = "rewind")]
    let _ = TypeId::of::<voidlith::engine::timeline::TimeControls>();
    #[cfg(feature = "clips")]
    let _ = TypeId::of::<voidlith::engine::clips::ClipOptions>();
    #[cfg(feature = "bugs")]
    let _ = TypeId::of::<voidlith::engine::bugs::BugReport>();
    let _ = TypeId::of::<voidlith::engine::hot_reload::HotReload>();
    let _ = TypeId::of::<voidlith::engine::world_ctx::WorldCtx<'static>>();
    let _ = TypeId::of::<voidlith::sim::SimState>();
    #[cfg(feature = "rewind")]
    let _ = TypeId::of::<voidlith::sim::SimSnapshot>();
    #[cfg(feature = "save")]
    let _ = TypeId::of::<voidlith::sim::SimSave>();
    #[cfg(all(feature = "rewind", feature = "sim-world"))]
    let _ = TypeId::of::<voidlith::world::WorldSnapshot>();
    #[cfg(all(feature = "save", feature = "sim-world"))]
    let _ = TypeId::of::<voidlith::world::WorldStateSave>();
    #[cfg(all(feature = "save", feature = "sim-world"))]
    let _ = TypeId::of::<voidlith::world::level::LevelSave>();
    let _ = TypeId::of::<voidlith::world::cycles::Cycle>();
    #[cfg(feature = "sim-weather")]
    let _ = TypeId::of::<voidlith::world::weather_look::WeatherLook>();
    #[cfg(feature = "sim-world")]
    let _ = TypeId::of::<voidlith::world::WaveField>();
    #[cfg(feature = "sim-world")]
    let _ = TypeId::of::<voidlith::world::WaveImpulse>();
    #[cfg(all(feature = "save", feature = "sim-world"))]
    let _ = TypeId::of::<voidlith::save::WaveFieldSave>();
    #[cfg(all(feature = "save", feature = "sim-world"))]
    let _ = TypeId::of::<voidlith::save::WaveImpulseSave>();
    let _ = TypeId::of::<voidlith::gfx::LightKind>();
    let _ = TypeId::of::<voidlith::gfx::FontId>();
    let _ = TypeId::of::<voidlith::gfx::Scaling>();
    let _ = TypeId::of::<voidlith::gfx::UiStyle>();
    let _ = TypeId::of::<voidlith::gfx::MenuState>();
    let _ = TypeId::of::<voidlith::gfx::MenuDirection>();
    let _ = TypeId::of::<voidlith::gfx::KeyCaptureOutcome>();
    let _ = TypeId::of::<voidlith::gfx::ListResult>();
    let _ = TypeId::of::<voidlith::gfx::TextFieldResult>();
    #[cfg(feature = "tiled")]
    let _ = TypeId::of::<voidlith::tiled::TiledMap>();
    let _ = TypeId::of::<voidlith::headless::Headless>();
    let _ = TypeId::of::<voidlith::input::PadFamily>();
    let _ = TypeId::of::<voidlith::input::ButtonIconSet>();
    #[cfg(feature = "gamepad")]
    let _ = TypeId::of::<voidlith::input::gamepad::Gamepads>();
    #[cfg(feature = "lua")]
    let _ = TypeId::of::<voidlith::script::Scripts>();
}

#[test]
fn workspace_enforces_one_way_sim_gfx_facade_dependency_graph() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root_toml = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let internal_toml = std::fs::read_to_string(root.join("crates/voidlith-internal/Cargo.toml")).unwrap();
    let dylib_toml = std::fs::read_to_string(root.join("crates/voidlith-dylib/Cargo.toml")).unwrap();
    let sim_toml = std::fs::read_to_string(root.join("crates/voidlith-sim/Cargo.toml")).unwrap();
    let gfx_toml = std::fs::read_to_string(root.join("crates/voidlith-gfx/Cargo.toml")).unwrap();

    assert!(root_toml.contains("[workspace]"), "root Cargo.toml must define the Cargo workspace");
    for member in ["crates/voidlith-sim", "crates/voidlith-gfx", "crates/voidlith-internal", "crates/voidlith-dylib"] {
        assert!(root_toml.contains(member), "workspace must include {member}");
    }
    assert!(root_toml.contains("voidlith-internal = { workspace = true }"), "root facade must depend on voidlith-internal");
    assert!(
        root_toml.contains("voidlith-dylib = { workspace = true, optional = true }"),
        "root facade must depend optionally on voidlith-dylib"
    );
    assert!(root_toml.contains("dynamic-linking = [\"dep:voidlith-dylib\"]"), "root Cargo.toml must expose opt-in dynamic-linking feature");

    let default_block = root_toml
        .split("default = [")
        .nth(1)
        .and_then(|s| s.split(']').next())
        .expect("root default features block");
    assert!(!default_block.contains("dynamic-linking"), "dynamic-linking must stay opt-in and not enter default features");

    assert!(internal_toml.contains("voidlith-sim = { workspace = true }"), "voidlith-internal must depend on voidlith-sim");
    assert!(internal_toml.contains("voidlith-gfx = { workspace = true }"), "voidlith-internal must depend on voidlith-gfx");
    assert!(
        !internal_toml.lines().any(|l| l.trim_start().starts_with("voidlith-dylib")),
        "voidlith-internal must not depend on voidlith-dylib"
    );

    assert!(dylib_toml.contains("crate-type = [\"dylib\"]"), "voidlith-dylib must build as a dylib");
    assert!(dylib_toml.contains("voidlith-internal = { workspace = true }"), "voidlith-dylib must re-link voidlith-internal");

    for forbidden in ["wgpu", "winit", "pollster", "cpal", "rtrb", "lewton", "gilrs", "mlua", "gif", "web-time", "wasm-bindgen", "web-sys", "voidlith-gfx"] {
        assert!(!sim_toml.contains(forbidden), "crates/voidlith-sim/Cargo.toml must not depend on `{forbidden}`");
    }

    assert!(gfx_toml.contains("voidlith-sim = { workspace = true }"), "voidlith-gfx must depend one-way on voidlith-sim");
    for forbidden in ["winit", "cpal", "rtrb", "lewton", "gilrs", "mlua", "gif", "web-time"] {
        assert!(!gfx_toml.contains(forbidden), "crates/voidlith-gfx/Cargo.toml must not depend on `{forbidden}`");
    }
    assert!(
        !gfx_toml.lines().any(|l| l.trim_start().starts_with("voidlith =")),
        "voidlith-gfx must not depend back on the root voidlith facade"
    );
}

#[cfg(not(any(target_arch = "wasm32", feature = "winit-wayland", feature = "winit-x11", feature = "winit-wayland-csd")))]
#[test]
fn headless_preset_run_reports_missing_windowing_backend() {
    #[cfg_attr(feature = "rewind", derive(Clone))]
    struct Dummy;
    impl voidlith::prelude::Game for Dummy {
        fn update(&mut self, _ctx: &mut voidlith::prelude::Ctx) {}
        fn draw(&self, _frame: &mut voidlith::prelude::Frame) {}
    }

    let err = voidlith::run(voidlith::prelude::Config::new("headless"), |_| Dummy).unwrap_err();
    assert!(err.contains("platform-desktop"), "expected actionable windowing error, got: {err}");
}
