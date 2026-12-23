//! Unified `HotReload` integration tests:
//! - Uniform `(mtime, len)` change detection (including same-mtime length-change script edits)
//! - Pause-mode reloads across art, shaders, maps, scripts, and tuning (`TimeControls`, `world_paused`, hit-stop)
//! - Deferred `Game::map_reloaded` delivery on the next simulation tick boundary before `Game::update`
//! - Single `hot_reload.enabled` toggle disabling all watching

use voidlith::headless::{HeadlessGame, save_png};
use voidlith::prelude::*;
use voidlith::gfx::custom::{CustomPass, PassId, Stage};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("voidlith-unified-hr-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn solid_png(path: &Path, w: u32, h: u32, rgb: [u8; 3]) {
    let rgba: Vec<u8> = (0..w * h).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    save_png(path, w, h, &rgba).unwrap();
}

fn pass_shader(channel: usize) -> String {
    let mask = ["vec3f(1.0, 0.0, 0.0)", "vec3f(0.0, 1.0, 0.0)", "vec3f(0.0, 0.0, 1.0)"][channel];
    format!(
        "{}fn custom(in: PassIn) -> vec4f {{\n    return vec4f(in.color.rgb * {mask}, in.color.a);\n}}\n",
        "// pad\n".repeat(channel + 1)
    )
}

fn copy_test_map(dir: &Dir) -> PathBuf {
    let src = Path::new("tests/assets/tiled/project");
    for name in ["classes.tmj", "floor.png"] {
        std::fs::copy(src.join(name), dir.0.join(name)).unwrap();
    }
    dir.0.join("classes.tmj")
}

fn add_map_object(path: &Path, id: u32, name: &str) {
    let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let objects = doc["layers"][1]["objects"].as_array_mut().unwrap();
    objects.push(json!({
        "id": id,
        "name": name,
        "type": "spawn",
        "x": 64,
        "y": 32,
        "width": 8,
        "height": 8,
        "rotation": 0,
        "visible": true
    }));
    doc["nextobjectid"] = json!(id + 1);
    std::fs::write(path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
}

fn cfg() -> Config {
    let mut c = Config::new("hot_reload");
    c.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() };
    c
}

#[derive(Clone)]
struct Paths {
    png: PathBuf,
    shader: PathBuf,
    map: PathBuf,
    tuning: PathBuf,
    #[cfg(feature = "lua")]
    script: PathBuf,
}

thread_local! {
    static INIT_PATHS: RefCell<Option<Paths>> = const { RefCell::new(None) };
}

#[derive(Clone)]
struct WatchAll {
    sprite: Sprite,
    pass: PassId,
    map: usize,
    #[cfg(feature = "lua")]
    actor: ActorId,
    events: Vec<(&'static str, u64)>,
}

impl WatchAll {
    fn init(ctx: &mut Ctx) -> Self {
        let p = INIT_PATHS.with(|cell| cell.borrow().clone().expect("INIT_PATHS set"));
        ctx.hot_reload.enabled = true;
        let sprite = ctx.assets.load_png(ctx.gfx, &p.png, Pivot::TopLeft).unwrap();
        let pass = ctx.gfx.custom_pass(CustomPass { shader: p.shader.to_str().unwrap(), stage: Stage::AfterQuantize, reads: &[] }).unwrap();
        let map = ctx.assets.load_tiled(ctx.gfx, &mut ctx.sim.world, &p.map, Vec2::ZERO, 10).unwrap();
        ctx.load_tuning(&p.tuning);
        #[cfg(feature = "lua")]
        let actor = {
            ctx.scripts.load_file("walker", &p.script).unwrap();
            ctx.spawn_scripted("walker", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap()
        };
        WatchAll {
            sprite,
            pass,
            map,
            #[cfg(feature = "lua")]
            actor,
            events: Vec::new(),
        }
    }
}

impl Game for WatchAll {

    fn map_reloaded(&mut self, ctx: &mut Ctx, _map: usize) {
        self.events.push(("map_reloaded", ctx.time.tick));
    }

    fn update(&mut self, ctx: &mut Ctx) {
        self.events.push(("update", ctx.time.tick));
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
        // Draw the watched PNG on top of everything.
        frame.sprite(self.sprite, Vec2::new(4.0, 4.0)).layer(20);
        frame.pass(self.pass);
    }
}

fn pixel(h: &HeadlessGame<WatchAll>, x: u32, y: u32) -> [u8; 3] {
    let (w, _, px) = h.engine.renderer.read_final();
    let i = ((y * w + x) * 4) as usize;
    [px[i], px[i + 1], px[i + 2]]
}

fn setup_all(dir: &Dir) -> (HeadlessGame<WatchAll>, Paths) {
    let png = dir.0.join("dot.png");
    solid_png(&png, 8, 8, [200, 200, 200]);
    let shader = dir.write("tint.wgsl", &pass_shader(0));
    let map = copy_test_map(dir);
    let tuning = dir.write("game.json", r#"{"settings": {"bloom": 0.25}}"#);
    #[cfg(feature = "lua")]
    let script = dir.write("walker.luau", "return { update = function(self) self.vel = vec2(1, 0) end }\n");
    let paths = Paths {
        png,
        shader,
        map,
        tuning,
        #[cfg(feature = "lua")]
        script,
    };
    INIT_PATHS.with(|cell| *cell.borrow_mut() = Some(paths.clone()));
    let h = HeadlessGame::new(&cfg(), 1, WatchAll::init).unwrap();
    (h, paths)
}

#[cfg(feature = "lua")]
#[test]
fn same_mtime_length_change_reloads_script() {
    let dir = Dir::new("same-mtime");
    let (mut h, paths) = setup_all(&dir);
    h.step();
    let actor = h.engine.game.actor;
    assert_eq!(h.engine.actors.get(actor).unwrap().pos.x, 1.0);

    // Rewrite with a different length while keeping the EXACT same modification time.
    let orig_mtime = std::fs::metadata(&paths.script).unwrap().modified().unwrap();
    std::fs::write(&paths.script, "return { update = function(self) self.vel = vec2(10, 0) end }\n").unwrap();
    std::fs::File::options().write(true).open(&paths.script).unwrap().set_modified(orig_mtime).unwrap();
    assert_eq!(std::fs::metadata(&paths.script).unwrap().modified().unwrap(), orig_mtime);

    for _ in 0..31 {
        h.step();
    }
    let before = h.engine.actors.get(actor).unwrap().pos.x;
    h.step();
    assert_eq!(h.engine.actors.get(actor).unwrap().pos.x - before, 10.0, "same-mtime length change reloaded the script");
    assert!(h.engine.scripts.take_errors().is_empty());
}

#[test]
fn reloads_work_while_paused_and_defer_map_reloaded_to_next_tick_before_update() {
    let dir = Dir::new("paused");
    let (mut h, paths) = setup_all(&dir);
    h.engine.enable_time_controls(60);
    h.step();
    assert_eq!(pixel(&h, 6, 6), [200, 0, 0], "grey sprite tinted red by pass 0");
    assert_eq!(h.engine.renderer.settings.bloom, 0.25);

    // Pause in TimeControls.
    h.engine.pause();
    h.step();
    let paused_tick = h.engine.time.tick;
    let map_idx = h.engine.game.map;
    let old_objects = h.engine.world.tilemaps[map_idx].objects.len();

    // Edit every watched file while paused.
    // Use a 10x10 PNG (different file length) with brighter grey so both PNG and shader reloads are observable.
    solid_png(&paths.png, 10, 10, [100, 240, 100]);
    std::fs::write(&paths.shader, pass_shader(1)).unwrap();
    std::fs::write(&paths.tuning, r#"{"settings": {"bloom": 0.85}}"#).unwrap();
    add_map_object(&paths.map, 99, "paused_bat");
    #[cfg(feature = "lua")]
    std::fs::write(&paths.script, "return { update = function(self) self.vel = vec2(7, 0) end }\n").unwrap();

    // Step 31 displayed frames while paused: no simulation ticks run.
    for _ in 0..31 {
        h.step();
    }
    assert_eq!(h.engine.time.tick, paused_tick, "still paused: no simulation tick ran");
    assert_eq!(pixel(&h, 6, 6), [0, 240, 0], "both PNG art and custom shader reloaded while paused");
    assert_eq!(h.engine.renderer.settings.bloom, 0.85, "tuning file reloaded while paused");
    assert_eq!(h.engine.world.tilemaps[map_idx].objects.len(), old_objects + 1, "map rebuilt while paused");
    assert!(
        !h.engine.game.events.iter().any(|(e, _)| *e == "map_reloaded"),
        "map_reloaded must be deferred until the next simulation tick"
    );

    // Resume and run one tick: map_reloaded must fire on this tick BEFORE update, and the reloaded script runs.
    #[cfg(feature = "lua")]
    let x_before = h.engine.actors.get(h.engine.game.actor).unwrap().pos.x;
    h.engine.game.events.clear();
    h.engine.resume();
    h.step();
    assert_eq!(
        h.engine.game.events,
        vec![("map_reloaded", paused_tick), ("update", paused_tick)],
        "map_reloaded fires on the next tick boundary before Game::update"
    );
    #[cfg(feature = "lua")]
    assert_eq!(
        h.engine.actors.get(h.engine.game.actor).unwrap().pos.x - x_before,
        7.0,
        "script reloaded while paused takes effect on the first resumed tick"
    );
}

#[test]
fn reloads_work_during_world_paused_and_hitstop() {
    let dir = Dir::new("world-pause-hitstop");
    let (mut h, paths) = setup_all(&dir);
    h.step();

    // 1. world_paused
    h.engine.time.pause_world(true);
    std::fs::write(&paths.shader, pass_shader(1)).unwrap();
    std::fs::write(&paths.tuning, r#"{"settings": {"bloom": 0.6}}"#).unwrap();
    for _ in 0..31 {
        h.step();
    }
    assert_eq!(pixel(&h, 6, 6), [0, 200, 0], "shader reloaded during world_paused");
    assert_eq!(h.engine.renderer.settings.bloom, 0.6, "tuning reloaded during world_paused");
    h.engine.time.pause_world(false);

    // 2. hit-stop: game_tick skips update while hitstop > 0, so map_reloaded must wait until hitstop ends.
    let tick_at_hitstop = h.engine.time.tick;
    h.engine.time.hitstop(35);
    h.engine.game.events.clear();
    std::fs::write(&paths.shader, pass_shader(2)).unwrap();
    std::fs::write(&paths.tuning, r#"{"settings": {"bloom": 0.9}}"#).unwrap();
    add_map_object(&paths.map, 100, "hitstop_bat");
    for _ in 0..31 {
        h.step();
    }
    assert_eq!(h.engine.time.tick, tick_at_hitstop, "still in hitstop");
    assert_eq!(pixel(&h, 6, 6), [0, 0, 200], "shader reloaded during hitstop");
    assert_eq!(h.engine.renderer.settings.bloom, 0.9, "tuning reloaded during hitstop");
    assert!(h.engine.game.events.is_empty(), "neither map_reloaded nor update runs during hitstop");

    // Finish hitstop and run one normal tick.
    for _ in 0..5 {
        h.step();
    }
    let first_reload = h.engine.game.events.iter().position(|(e, _)| *e == "map_reloaded").expect("map_reloaded fired after hitstop");
    let first_update = h.engine.game.events.iter().position(|(e, _)| *e == "update").expect("update fired after hitstop");
    assert!(first_reload < first_update, "map_reloaded fired before update after hitstop: {:?}", h.engine.game.events);
}

#[test]
fn disabled_hot_reload_skips_all_subsystems() {
    let dir = Dir::new("disabled");
    let (mut h, paths) = setup_all(&dir);
    h.step();
    h.engine.hot_reload.enabled = false;

    let map_idx = h.engine.game.map;
    let old_objects = h.engine.world.tilemaps[map_idx].objects.len();

    // Edit every watched file while hot_reload is disabled.
    solid_png(&paths.png, 10, 10, [100, 240, 100]);
    std::fs::write(&paths.shader, pass_shader(1)).unwrap();
    std::fs::write(&paths.tuning, r#"{"settings": {"bloom": 0.95}}"#).unwrap();
    add_map_object(&paths.map, 101, "ignored_bat");
    #[cfg(feature = "lua")]
    std::fs::write(&paths.script, "return { update = function(self) self.vel = vec2(99, 0) end }\n").unwrap();

    #[cfg(feature = "lua")]
    let x_before = h.engine.actors.get(h.engine.game.actor).unwrap().pos.x;
    for _ in 0..65 {
        h.step();
    }
    assert_eq!(pixel(&h, 6, 6), [200, 0, 0], "PNG and shader did not reload while disabled");
    assert_eq!(h.engine.renderer.settings.bloom, 0.25, "tuning did not reload while disabled");
    assert_eq!(h.engine.world.tilemaps[map_idx].objects.len(), old_objects, "map did not reload while disabled");
    assert!(!h.engine.game.events.iter().any(|(e, _)| *e == "map_reloaded"));
    #[cfg(feature = "lua")]
    assert_eq!(h.engine.actors.get(h.engine.game.actor).unwrap().pos.x - x_before, 65.0, "script kept moving at 1 px/tick while disabled");
}

#[cfg(all(feature = "lua", feature = "hot-reload-notices"))]
mod notices {
    use super::*;
    use std::time::Duration;

    #[derive(Clone)]
    struct Mover {
        actor: ActorId,
    }

    impl Game for Mover {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }

    fn script(speed: u32) -> String {
        format!("return {{ update = function(self) self.vel = vec2({speed}, 0) end }}\n")
    }

    const NOTICES_ONLY: u32 = 1_000_000;

    fn broken_script(speed: u32) -> String {
        format!("return {{ update = function(self) self.vel = vec2({speed}, 0) end\n")
    }

    fn reloads_of_broken_scripts(h: &mut HeadlessGame<Mover>) -> usize {
        h.engine.scripts.take_errors().len()
    }

    fn notice_only_mover(path: &Path) -> HeadlessGame<Mover> {
        let path = path.to_path_buf();
        let mut h = HeadlessGame::without_gpu(&cfg(), 1, move |ctx| {
            ctx.hot_reload.enabled = true;
            ctx.hot_reload.set_interval(NOTICES_ONLY);
            ctx.scripts.load_file("mover", &path).unwrap();
            let actor = ctx.spawn_scripted("mover", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
            Mover { actor }
        })
        .unwrap();
        h.step();
        assert!(h.engine.hot_reload.watching(), "the first frame with hot reload on starts the watcher");
        h
    }

    fn speed(h: &HeadlessGame<Mover>) -> f32 {
        h.engine.actors.get(h.engine.game.actor).unwrap().vel.x
    }

    fn let_the_notice_arrive() {
        std::thread::sleep(Duration::from_millis(300));
    }

    #[test]
    fn a_notice_reloads_on_the_next_frame() {
        let dir = Dir::new("notice");
        let path = dir.write("mover.luau", &script(1));
        let mut h = notice_only_mover(&path);
        assert_eq!(speed(&h), 1.0);
        std::fs::write(&path, script(3)).unwrap();
        let_the_notice_arrive();
        h.step();
        assert_eq!(speed(&h), 3.0, "the frame after the notice reloaded the script");
        assert!(h.engine.scripts.take_errors().is_empty());
    }

    #[test]
    fn a_rename_save_is_seen() {
        let dir = Dir::new("rename");
        let path = dir.write("mover.luau", &script(1));
        let mut h = notice_only_mover(&path);
        for (n, want) in [4, 5, 6].into_iter().enumerate() {
            let tmp = dir.write(&format!(".mover.luau.{n}.tmp"), &script(want));
            std::fs::rename(&tmp, &path).unwrap();
            let_the_notice_arrive();
            h.step();
            assert_eq!(speed(&h), want as f32, "save {n} by rename reloaded on the next frame");
        }
        assert!(h.engine.scripts.take_errors().is_empty());
    }

    #[test]
    fn one_save_reloads_once() {
        let dir = Dir::new("once");
        let path = dir.write("mover.luau", &script(1));
        let mut h = notice_only_mover(&path);
        h.engine.hot_reload.set_interval(30);
        std::fs::write(&path, broken_script(2)).unwrap();
        let_the_notice_arrive();
        h.step_ticks(70);
        assert_eq!(reloads_of_broken_scripts(&mut h), 1, "a save written in place reloads once, across two 30-frame looks");
        let tmp = dir.write(".mover.luau.tmp", &broken_script(3));
        std::fs::rename(&tmp, &path).unwrap();
        let_the_notice_arrive();
        h.step_ticks(70);
        assert_eq!(reloads_of_broken_scripts(&mut h), 1, "a save by rename reloads once");
        assert_eq!(speed(&h), 1.0, "the old version stays");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_watcher_falls_back_to_polling() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Dir::new("unwatchable");
        let path = dir.write("mover.luau", &script(1));
        // Write and search, no read: the file can be read and saved, but its folder not watched.
        std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o300)).unwrap();
        let readable = std::fs::read_dir(&dir.0).is_ok();
        let result = std::panic::catch_unwind(|| {
            if readable {
                eprintln!("skipped: the folder stays readable to this user, so watching it cannot fail");
                return;
            }
            let mut h = notice_only_mover(&path);
            h.engine.hot_reload.set_interval(30);
            std::fs::write(&path, script(7)).unwrap();
            let_the_notice_arrive();
            h.step();
            assert_eq!(speed(&h), 1.0, "no notice comes from a folder that is not watched");
            assert!(h.step_until(30, |e| e.actors.get(e.game.actor).unwrap().vel.x == 7.0), "the 30-frame look reloads the save");
        });
        std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o700)).unwrap();
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    #[test]
    fn disabled_hot_reload_ignores_notices() {
        let dir = Dir::new("notice-off");
        let path = dir.write("mover.luau", &script(1));
        let mut h = notice_only_mover(&path);
        h.engine.hot_reload.enabled = false;
        std::fs::write(&path, script(8)).unwrap();
        let_the_notice_arrive();
        h.step_ticks(5);
        assert_eq!(speed(&h), 1.0, "nothing reloads while hot reload is off");
        h.engine.hot_reload.enabled = true;
        h.step();
        assert_eq!(speed(&h), 8.0, "the save is seen on the first frame hot reload is on again");

        let off = HeadlessGame::without_gpu(&cfg(), 1, |ctx| {
            ctx.hot_reload.enabled = false;
            Mover { actor: ctx.actors.spawn(Actor::at(Vec2::ZERO)).unwrap() }
        });
        let mut off = off.unwrap();
        off.step_ticks(5);
        assert!(!off.engine.hot_reload.watching(), "a game with hot reload off starts no watcher");
    }
}
