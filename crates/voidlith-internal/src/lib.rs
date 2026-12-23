//! voidlith: a library for pixel-art games with GPU effects. See SPEC.md.

pub(crate) use voidlith_sim::{bubbles, color, error_sink, fx, lights, sim_state, time};
#[cfg(feature = "sim-actors")]
pub(crate) use voidlith_sim::actors;
#[cfg(feature = "sim-weather")]
pub(crate) use voidlith_sim::weather;
#[cfg(all(any(feature = "save", feature = "lua"), feature = "sim-actors"))]
pub(crate) use voidlith_sim::noise;
#[cfg(all(any(feature = "lua", feature = "tiled"), feature = "sim-world"))]
pub(crate) use voidlith_sim::solids;
#[cfg(feature = "save")]
pub(crate) use voidlith_sim::{transition, tween};

#[cfg(any(target_arch = "wasm32", feature = "winit-wayland", feature = "winit-x11", feature = "winit-wayland-csd"))]
pub(crate) mod app;
#[cfg(not(any(target_arch = "wasm32", feature = "winit-wayland", feature = "winit-x11", feature = "winit-wayland-csd")))]
pub(crate) mod app {
    use crate::engine::{Config, Ctx, Game};

    /// Opens a window and runs the game until it is closed.
    ///
    /// Returns an error when built without a windowing backend (for example with `platform-headless`).
    pub fn run<G: Game>(_cfg: Config, _init: impl Fn(&mut Ctx) -> G + Send + Sync + 'static) -> Result<(), String> {
        Err("windowed mode is unavailable without a windowing backend; enable `platform-desktop`, `winit-wayland`, or `winit-x11`".into())
    }
}
pub mod assets;
pub mod audio;
#[cfg(feature = "sim-actors")]
pub(crate) mod behaviour;
#[cfg(feature = "bugs")]
pub(crate) mod bugs;
#[cfg(feature = "clips")]
pub(crate) mod clips;
#[cfg(feature = "debug-overlay")]
pub(crate) mod debug_panels;
pub(crate) mod diagnostics;
#[cfg(any(feature = "tiled", feature = "aseprite"))]
pub(crate) mod edits;
pub mod engine;
pub(crate) mod foresight;
#[cfg(feature = "gamepad")]
pub(crate) mod gamepad;
pub mod gfx;
pub mod headless;
pub(crate) mod headless_sim;
pub(crate) mod hot_reload;
pub mod input;
#[cfg(feature = "tiled")]
pub(crate) mod level;
#[cfg(feature = "tiled")]
pub(crate) mod object_editor;
#[cfg(feature = "aseprite")]
pub(crate) mod sheet_editor;
#[cfg(feature = "save")]
pub mod save;
#[cfg(feature = "lua")]
pub mod script;
#[cfg(all(not(feature = "lua"), feature = "save"))]
#[path = "script/save.rs"]
pub(crate) mod script_save;
pub mod sim;
#[cfg(feature = "tiled")]
pub mod tiled;
pub(crate) mod tick;
pub(crate) mod timeline;
pub(crate) mod prefs;
pub(crate) mod user_dir;
pub(crate) mod tuning;
pub(crate) mod window;
#[cfg(all(target_arch = "wasm32", feature = "lua"))]
mod wasm_libc;
pub mod world;
pub(crate) mod world_ctx;

pub use engine::run;
pub use user_dir::{UserFiles, user_dir};

/// Everyday types imported by most games (`use voidlith::prelude::*;`).
///
/// Advanced types, subsystem limits (`MAX_*`), and physics, weather, or rendering tuning
/// constants live under their canonical top-level modules (`engine`, `world`, `sim`, `gfx`,
/// `audio`, `input`, `assets`, `tiled`, `save`, `script`, `headless`).
pub mod prelude {
    // Core loop & boot
    pub use crate::engine::{Config, Ctx, Game};
    // Math & colour
    pub use crate::sim::color::Color;
    pub use glam::{IVec2, UVec2, Vec2};
    // Rendering & camera
    pub use crate::gfx::{Frame, GfxConfig, Light, Palette, Renderer, Settings, Shadow, Sprite, TextureFilter};
    pub use crate::sim::camera::Camera;
    // World & terrain
    #[cfg(feature = "sim-world")]
    pub use crate::world::materials::Material;
    #[cfg(feature = "tiled")]
    pub use crate::world::Level;
    #[cfg(feature = "sim-world")]
    pub use crate::world::{MovingSolid, SolidId, Terrain, Tilemap, World};
    // Simulation
    #[cfg(feature = "sim-actors")]
    pub use crate::sim::actors::{Actor, ActorId};
    pub use crate::sim::fx::Impact;
    pub use crate::sim::time::{Rng, Time};
    // Assets, audio & input
    pub use crate::assets::{Pivot, SheetId};
    pub use crate::audio::{Play, Sound};
    pub use crate::input::{Input, Key, MouseButton};
}

#[cfg(test)]
pub(crate) mod test_alloc {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    }

    struct Counting;

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static GLOBAL: Counting = Counting;

    pub(crate) fn alloc_count() -> u64 {
        ALLOCATIONS.with(|c| c.get())
    }
}

#[cfg(all(test, feature = "lua", feature = "rewind"))]
mod fx_lua_tests {
    use crate::actors::Actor;
    use crate::assets::Assets;
    use crate::audio::Audio;
    use crate::gfx::frame::{Frame, FrameData};
    use crate::input::Input;
    use crate::script::{Scripts, ScriptsSnapshot};
    use crate::sim_state::SimState;
    use crate::test_alloc::alloc_count;
    use crate::tuning::Tuning;
    use crate::world_ctx::WorldCtx;
    use glam::Vec2;

    #[test]
    fn lua_draw_primitives_steady_state_does_not_allocate() {
        let mut sim = SimState::new(60, 7, 32);
        let mut scripts = Scripts::new(32).expect("Lua host");
        let assets = Assets::default();
        let mut input = Input::default();
        let mut audio = Audio::silent();
        let mut tuning = Tuning::default();
        let mut fd = FrameData::new(64, 64, 64, 16, 16, 16, 16, 16, 16, 8192, 16384);

        let src = "
            local opts = { color = 0x00ff80, width = 2, layer = 100, emissive = 0.5, gloss = 0.25, opacity = 1, unlit = true, casts_shadow = false, ticks = 1 }
            return {
                update = function(self)
                    draw.line(vec2(2, 4), vec2(20, 4))
                    draw.circle(vec2(30, 16), 4, opts)
                    draw.ring(vec2(44, 16), 6, 2, opts)
                    draw.rect(vec2(6, 20), vec2(8, 6), opts)
                end,
            }
        ";
        scripts.load_source("drawer", src).unwrap();
        let id = sim.actors.spawn(Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(10.0, 10.0)) }).unwrap();
        {
            let mut wctx = WorldCtx {
                sim: &mut sim,
                gfx: None,
                assets: &assets,
                input: &mut input,
                audio: &mut audio,
                tuning: &mut tuning,
            };
            scripts.attach(&mut wctx, id, "drawer");
        }
        let mut snap = sim.snapshot();
        let mut script_snap = ScriptsSnapshot::default();
        scripts.save(&sim.actors, &mut script_snap);

        let mut step_once = |sim: &mut SimState, scripts: &mut Scripts, fd: &mut FrameData, snap: &mut crate::sim_state::SimSnapshot, script_snap: &mut ScriptsSnapshot| {
            sim.actors.clock(sim.time.bubbles());
            sim.fx.set_in_tick(true);
            scripts.tick(&mut WorldCtx {
                sim,
                gfx: None,
                assets: &assets,
                input: &mut input,
                audio: &mut audio,
                tuning: &mut tuning,
            });
            sim.fx.set_in_tick(false);
            sim.time.tick += 1;
            sim.fx.tick(false);
            sim.save(snap);
            scripts.save(&sim.actors, script_snap);
            fd.clear();
            let mut frame = Frame { d: fd, alpha: 0.0, virt: Vec2::new(64.0, 36.0), guard: 0, time: 0.0, tick: 0, input: None, tuning: None, locale: None, rewinding: false };
            frame.draw_fx(&mut sim.fx, 0.0);
        };

        for _ in 0..30 {
            step_once(&mut sim, &mut scripts, &mut fd, &mut snap, &mut script_snap);
        }
        assert!(scripts.take_errors().is_empty());
        assert_eq!(sim.fx.active_prims(), 4);

        let before = alloc_count();
        for _ in 0..60 {
            step_once(&mut sim, &mut scripts, &mut fd, &mut snap, &mut script_snap);
        }
        let after = alloc_count();
        assert!(scripts.take_errors().is_empty());
        assert_eq!(sim.fx.active_prims(), 4);
        assert_eq!(after - before, 0, "Lua draw.* steady-state tick + draw + save allocated {} times", after - before);
    }
}
