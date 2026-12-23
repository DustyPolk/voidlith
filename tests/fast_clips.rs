//! Rolling async `CheckpointRing`, bounded `InputLog` pruning, and O(1) fast clips
//! integration tests (ADR-0004).

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::gfx::LayerCfg;
use voidlith::gfx::fluid::{FluidLook, FluidSettings};
use voidlith::gfx::paint::{Paint, PaintMode};
use voidlith::gfx::particles::{Burst, ParticleKind, Spawn};
use voidlith::save::{from_json, to_json};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const TERRAIN_LAYER: u8 = 10;
const SPRITE_LAYER: u8 = 11;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct FastClipDto {
    step_count: u32,
    cam_x: f32,
    runner_pos: [f32; 2],
}

#[derive(Clone)]
struct FastClipScene {
    step_count: u32,
    cam_x: f32,
    runner: ActorId,
    runner_pos: Vec2,
    platform: Sprite,
    actor_sprite: Sprite,
    scorch: Sprite,
    decal: Sprite,
}

fn make_solid_sprite(gfx: &mut Renderer, w: u32, h: u32, rgba: [u8; 4], pivot: (i32, i32)) -> Sprite {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        px.extend_from_slice(&rgba);
    }
    gfx.sprite_from_rgba(w, h, &px, pivot)
}

impl FastClipScene {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.gfx.set_layer(TERRAIN_LAYER, LayerCfg { paint: 1, ..Default::default() });
        ctx.gfx.set_layer(SPRITE_LAYER, LayerCfg { paint: 1, ..Default::default() });

        ctx.gfx.settings.lighting = true;
        ctx.gfx.settings.ambient = Color::linear(0.15, 0.17, 0.23);
        ctx.gfx.settings.sky_top = Color::linear(0.05, 0.08, 0.16);
        ctx.gfx.settings.sky_bottom = Color::linear(0.12, 0.16, 0.24);
        ctx.gfx.settings.bloom = 0.3;
        ctx.gfx.settings.bloom_threshold = 0.9;
        ctx.gfx.settings.fluid = Some(FluidSettings { half: false, iterations: 10, buoyancy: 0.08, keep_dye: 0.99, keep_velocity: 0.995, look: FluidLook::fire(), ..Default::default() });

        // Kind 0: glowing sparks (main ring, fluid-carried, bounces off terrain)
        ctx.gfx.particles.set_kind(
            0,
            ParticleKind { gravity: 0.08, drag: 0.015, bounce: 0.45, friction: 0.25, emissive: 2.0, fade_ticks: 24.0, collide: true, layer: 20, fluid: 0.35, ..Default::default() },
        );
        // Kind 1: streak sparks (streak slice)
        ctx.gfx.particles.set_kind(
            1,
            ParticleKind { gravity: 0.05, drag: 0.01, bounce: 0.3, friction: 0.2, emissive: 1.6, fade_ticks: 18.0, collide: true, layer: 22, streak: 4.0, fluid: 0.25, ..Default::default() },
        );
        // Kind 2: additive embers
        ctx.gfx.particles.set_kind(
            2,
            ParticleKind { gravity: -0.02, drag: 0.02, emissive: 2.1, fade_ticks: 20.0, collide: false, layer: 24, fluid: 0.4, additive: true, ..Default::default() },
        );

        let t = ctx.world.create_terrain(160, 96, Vec2::new(-16.0, -8.0), TERRAIN_LAYER);
        t.generate_materials(|x, y| {
            if y >= 76 {
                Some(([96, 92, 106, 255], Material::Rock))
            } else if (74..82).contains(&x) && (42..64).contains(&y) {
                Some(([112, 98, 92, 255], Material::Rock))
            } else {
                None
            }
        });

        ctx.lights.place(Light::point(Vec2::new(64.0, 38.0), 76.0).color(Color::hex(0xffcc88)).intensity(1.3));

        let runner = ctx
            .actors
            .spawn(Actor {
                half_width: 4.0,
                height: 8.0,
                layer: SPRITE_LAYER,
                ..Actor::at(Vec2::new(28.0, 56.0))
            })
            .expect("spawn runner actor");

        let platform = make_solid_sprite(ctx.gfx, 36, 12, [140, 145, 160, 255], (0, 0));
        let actor_sprite = make_solid_sprite(ctx.gfx, 8, 8, [235, 195, 95, 255], (4, 8));
        let scorch = make_solid_sprite(ctx.gfx, 10, 10, [255, 255, 255, 255], (5, 5));
        let decal = make_solid_sprite(ctx.gfx, 8, 8, [220, 60, 40, 255], (4, 4));

        FastClipScene { step_count: 0, cam_x: 64.0, runner, runner_pos: Vec2::new(28.0, 56.0), platform, actor_sprite, scorch, decal }
    }
}

impl Game for FastClipScene {

    fn update(&mut self, ctx: &mut Ctx) {
        // R held turns time back (only `a_clip_of_a_held_rewind...` presses it).
        if ctx.input.key_down(Key::R) {
            ctx.time.rewinding(true);
        }
        self.step_count += 1;
        let t = self.step_count;

        // Drive moving actor from recorded input so input replay fidelity is verified too.
        let dir = ctx.input.axis(Key::A, Key::D);
        let jump = ctx.input.key_pressed(Key::Space);
        if let Some(a) = ctx.actors.get_mut(self.runner) {
            a.vel.x = dir * 1.1;
            if jump && a.on_ground {
                a.vel.y = -2.4;
            }
            if a.pos.x < 12.0 {
                a.pos.x = 12.0;
            } else if a.pos.x > 116.0 {
                a.pos.x = 116.0;
            }
            self.runner_pos = a.pos;
        }

        if t % 15 == 0 {
            self.cam_x = 64.0 + ((t / 15) % 5) as f32 - 2.0;
        }

        // Emit fluid smoke/fire plume and velocity swirl every tick.
        ctx.gfx.fluid_emit(Vec2::new(42.0, 58.0), [1.1, 0.9, 0.0, 0.0], 7.0);
        ctx.gfx.fluid_impulse(Vec2::new(42.0, 58.0), Vec2::new(0.16, -0.30), 14.0);

        // Spawn main-ring sparks, streak sparks, and additive embers deterministically.
        for _ in 0..2 {
            let vx = ctx.rng.range(-1.4, 1.4);
            let vy = ctx.rng.range(-2.1, -0.6);
            ctx.gfx.particles.spawn(Spawn { pos: Vec2::new(42.0, 54.0), vel: Vec2::new(vx, vy), rgb: [255, 185, 65], life: 70.0, kind: 0 });
        }
        if t % 2 == 0 {
            let vx = ctx.rng.range(-1.6, 1.6);
            let vy = ctx.rng.range(-2.3, -1.0);
            ctx.gfx.particles.spawn(Spawn { pos: Vec2::new(84.0, 50.0), vel: Vec2::new(vx, vy), rgb: [90, 200, 255], life: 55.0, kind: 1 });
        }
        if t % 3 == 0 {
            ctx.gfx.particles.spawn(Spawn {
                pos: Vec2::new(42.0 + ctx.sim.rng.range(-5.0, 5.0), 56.0),
                vel: Vec2::new(ctx.sim.rng.range(-0.3, 0.3), -0.4),
                rgb: [255, 120, 40],
                life: 50.0,
                kind: 2,
            });
        }
        if t % 40 == 10 {
            ctx.gfx.burst(Burst::new(Vec2::new(64.0, 32.0), 12).kind(0).speed(0.5, 1.5).life(35.0, 60.0).rgb([255, 220, 120]).seed(t));
        }

        // Stamp persistent scorch marks & decals early (long before checkpoints) AND periodically.
        if t == 5 || t == 40 || t == 200 || t == 500 || t == 780 {
            let ox = ((t as f32 * 9.0) % 64.0) + 16.0;
            ctx.gfx.paint(1, Paint::sprite(self.scorch, Vec2::new(ox, 68.0)).mode(PaintMode::Darken).strength(0.65));
            ctx.gfx.paint(1, Paint::sprite(self.decal, Vec2::new(24.0 + (t as f32 % 16.0), 42.0)));
        }
    }

    fn while_rewinding(&mut self, ctx: &mut Ctx) {
        if !ctx.input.key_down(Key::R) {
            ctx.time.rewinding(false);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(self.cam_x, 36.0));
        frame.sprite(self.platform, Vec2::new(14.0, 38.0)).layer(SPRITE_LAYER);
        frame.sprite(self.actor_sprite, self.runner_pos).layer(SPRITE_LAYER);
    }

    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        let dto = FastClipDto { step_count: self.step_count, cam_x: self.cam_x, runner_pos: self.runner_pos.into() };
        Ok(Some(to_json(&dto)?))
    }

    fn load_state(&mut self, _game_version: &str, bytes: &[u8]) -> Result<(), String> {
        let dto: FastClipDto = from_json(bytes)?;
        self.step_count = dto.step_count;
        self.cam_x = dto.cam_x;
        self.runner_pos = dto.runner_pos.into();
        Ok(())
    }
}

fn scene_cfg(seed: u64) -> Config {
    let mut cfg = Config::new("fast-clips-test");
    cfg.seed = seed;
    cfg.save_version = "fc-v1".into();
    cfg.gfx = GfxConfig {
        virtual_size: (128, 72),
        guard: 8,
        max_sprites: 256,
        max_particles: 2048,
        max_streaks: 1024,
        max_paint_chunks: 16,
        ..Default::default()
    };
    cfg
}

fn out_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn read_png(path: &Path) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

fn count_diff_pixels(a: &[u8], b: &[u8]) -> usize {
    a.chunks_exact(4).zip(b.chunks_exact(4)).filter(|(pa, pb)| pa != pb).count()
}

fn drive_input(h: &mut HeadlessGame<FastClipScene>, tick: u64) {
    let phase = (tick / 45) % 2;
    h.engine.input.set_key(Key::D, phase == 0);
    h.engine.input.set_key(Key::A, phase == 1);
    h.engine.input.set_key(Key::Space, tick % 37 == 0);
}

#[test]
fn deep_session_clip_uses_checkpoint_bounds_input_log_and_matches_live_pixels() {
    let mut h = HeadlessGame::new(&scene_cfg(42), 1, FastClipScene::init).unwrap();
    h.engine.clips.dir = out_dir("fast_clips_deep");
    h.engine.keep_clips(4); // 240 ticks -> checkpoint interval 120 ticks

    let end = 960u64; // 16 seconds at 60 Hz
    let first = end - 238; // 120 frames, every 2nd tick from 722..=960
    let mut live_frames = Vec::new();
    let mut frame_at_840 = None;

    for tick in 0..end {
        drive_input(&mut h, tick);
        h.step();
        let at = h.engine.time.played();
        if at == 840 {
            frame_at_840 = Some(h.engine.renderer.read_final());
        }
        if at >= first && (at - first).is_multiple_of(2) {
            live_frames.push((at, h.engine.renderer.read_final()));
        }
    }
    assert_eq!(h.engine.time.played(), end);
    assert_eq!(live_frames.len(), 120);

    // Rolling checkpoints completed asynchronously and are capped at 3.
    let cp_count = h.engine.checkpoint_count();
    assert!((1..=3).contains(&cp_count), "expected 1..=3 rolling checkpoints, got {cp_count}");

    // InputLog was pruned cleanly to O(1) length (strictly less than session length 960).
    let log_len = h.engine.input_log_len();
    let log_start = h.engine.input_log().unwrap().start_tick();
    assert!(log_start >= 600, "expected pruned input log start >= 600, got {log_start}");
    assert!(log_len < 900 && log_len <= 360, "expected bounded input log len <= 360, got {log_len}");

    // Save 4-second clip and verify checkpoint acceleration + pixel-for-pixel parity!
    h.engine.save_clip(4.0).expect("save_clip(4.0) must start");
    assert!(h.engine.last_clip_used_checkpoint(), "deep-session clip must accelerate from a checkpoint");
    let cp_tick = h.engine.last_clip_checkpoint_tick().expect("checkpoint tick recorded");
    assert!(cp_tick >= 600 && cp_tick <= first, "expected checkpoint tick in [600, {first}], got {cp_tick}");

    let clip = h.engine.wait_for_clip().expect("clip pending").expect("clip must succeed");
    assert_eq!(clip.frames, 120);

    for (idx, (at, (lw, lh, lpx))) in live_frames.iter().enumerate() {
        let (cw, ch, cpx) = read_png(&clip.folder.join(format!("{idx:04}.png")));
        assert_eq!((cw, ch), (*lw, *lh), "clip frame {idx} (tick {at}) size mismatch");
        let diffs = count_diff_pixels(lpx, &cpx);
        assert_eq!(diffs, 0, "clip frame {idx} (tick {at}) differed from live render by {diffs} pixels (sparks/paint/smoke/actors)");
    }

    // Boundary check: request a clip whose `first` lands directly on a checkpoint tick (`cp.played() == first`).
    // Checkpoint at 840: at `played == 960`, asking for 121 ticks (`2.02` s -> 61 frames -> `first = 960 - 120 = 840`)!
    h.engine.save_clip(121.0 / 60.0).expect("boundary clip must start");
    assert!(h.engine.last_clip_used_checkpoint());
    assert_eq!(h.engine.last_clip_checkpoint_tick(), Some(840));
    let boundary_clip = h.engine.wait_for_clip().unwrap().unwrap();
    assert_eq!(boundary_clip.frames, 61);
    let (bw0, bh0, bpx0) = read_png(&boundary_clip.folder.join("0000.png"));
    let (lw840, lh840, lpx840) = frame_at_840.expect("captured live frame at 840");
    assert_eq!((bw0, bh0), (lw840, lh840));
    assert_eq!(count_diff_pixels(&lpx840, &bpx0), 0, "checkpoint-aligned first frame (tick 840) must match live pixel-for-pixel");
    let (bwl, bhl, bpxl) = read_png(&boundary_clip.folder.join("0060.png"));
    let (_, (lw_end, lh_end, lpx_end)) = live_frames.last().unwrap();
    assert_eq!((bwl, bhl), (*lw_end, *lh_end));
    assert_eq!(count_diff_pixels(lpx_end, &bpxl), 0, "checkpoint-aligned last frame (tick 960) must match live pixel-for-pixel");
}

#[test]
fn early_clip_before_first_checkpoint_falls_back_to_tick_zero() {
    let mut h = HeadlessGame::new(&scene_cfg(7), 1, FastClipScene::init).unwrap();
    h.engine.clips.dir = out_dir("fast_clips_early");
    h.engine.keep_clips(4); // first checkpoint interval = 120 ticks

    let end = 30u64;
    let first = 2u64; // 15 frames: ticks 2, 4, ..., 30
    let mut live_frames = Vec::new();
    for tick in 0..end {
        drive_input(&mut h, tick);
        h.step();
        let at = h.engine.time.played();
        if at >= first && (at - first).is_multiple_of(2) {
            live_frames.push((at, h.engine.renderer.read_final()));
        }
    }
    assert_eq!(live_frames.len(), 15);
    assert_eq!(h.engine.checkpoint_count(), 0, "no checkpoint should exist before tick 120");
    assert_eq!(h.engine.input_log().unwrap().start_tick(), 0);

    h.engine.save_clip(1.0).expect("early clip must start");
    assert!(!h.engine.last_clip_used_checkpoint(), "early clip must use tick-0 fallback");
    assert_eq!(h.engine.last_clip_checkpoint_tick(), None);

    let clip = h.engine.wait_for_clip().unwrap().expect("early clip must succeed via tick-0 fallback");
    assert_eq!(clip.frames, 15);

    for (idx, (at, (lw, lh, lpx))) in live_frames.iter().enumerate() {
        let (cw, ch, cpx) = read_png(&clip.folder.join(format!("{idx:04}.png")));
        assert_eq!((cw, ch), (*lw, *lh));
        let diffs = count_diff_pixels(lpx, &cpx);
        assert_eq!(diffs, 0, "early clip frame {idx} (tick {at}) differed by {diffs} pixels");
    }
}

#[test]
fn explicit_record_input_and_time_controls_are_not_pruned_by_checkpoints() {
    // 1. Explicit `record_input` must NEVER be pruned even when checkpoints roll forward.
    {
        let mut h = HeadlessGame::new(&scene_cfg(19), 1, FastClipScene::init).unwrap();
        h.engine.clips.dir = out_dir("fast_clips_record_input");
        h.engine.record_input(1024);
        h.engine.keep_clips(4); // interval = 120, kept = 240

        for tick in 0..600u64 {
            drive_input(&mut h, tick);
            h.step();
        }
        assert!(h.engine.checkpoint_count() >= 1 && h.engine.checkpoint_count() <= 3, "checkpoints still complete alongside record_input");
        let log = h.engine.input_log().expect("input log active");
        assert_eq!(log.start_tick(), 0, "explicit record_input must never be pruned");
        assert_eq!(log.len(), 600);
        assert!(log.seed().is_some(), "seed at tick 0 must be preserved for explicit record_input");

        let recorded = h.engine.stop_recording().expect("stop_recording returns full log");
        assert_eq!((recorded.start_tick(), recorded.len()), (0, 600));
        assert!(recorded.seed().is_some());

        // Once explicit recording stops, rolling checkpoint pruning resumes cleanly!
        for tick in 600..750u64 {
            drive_input(&mut h, tick);
            h.step();
        }
        let log = h.engine.input_log().expect("clips still keep input log");
        assert!(log.start_tick() > 0 && log.len() < 500, "pruning resumes after stop_recording: start={}, len={}", log.start_tick(), log.len());
    }

    // 2. Debug time controls (`enable_time_controls(history)`) must NEVER have their scrubber
    // window pruned by rolling checkpoints, and `edit_state` must clear stale checkpoints.
    {
        let mut h = HeadlessGame::new(&scene_cfg(23), 1, FastClipScene::init).unwrap();
        h.engine.clips.dir = out_dir("fast_clips_time_controls");
        h.engine.enable_time_controls(450); // wider than keep_clips(4) = 240!
        h.engine.keep_clips(4);

        for tick in 0..720u64 {
            drive_input(&mut h, tick);
            h.step();
        }
        assert_eq!(h.engine.checkpoint_count(), 3);
        let log = h.engine.input_log().expect("input log active");
        assert!(
            log.start_tick() <= 720 - 450,
            "time controls window [270..720] must not be pruned by 4s checkpoints: start={}",
            log.start_tick()
        );

        // Scrub back 400 ticks (beyond clip window 240, within time controls window 450) and replay!
        let at = h.engine.scrub_by(-400).expect("scrub back 400 ticks must succeed");
        assert_eq!(at, 320);
        let end = h.engine.replay_recorded().expect("replay_recorded from tick 320 must succeed");
        assert_eq!(end, 720);

        // `edit_state` invalidates rolling checkpoints so stale checkpoints from another timeline are never reused.
        h.engine.edit_state(|e| {
            e.game.cam_x += 3.0;
        });
        assert_eq!(h.engine.checkpoint_count(), 0, "edit_state must clear rolling checkpoints");
    }

    // 3. Longer clip windows (`keep_clips(12)` = 720 ticks > 600) retain enough checkpoints
    // so pruning and full-length `save_clip(12.0)` both work cleanly, and `load_world` seeds
    // its checkpoint so clips work right after loading a save!
    {
        let mut h = HeadlessGame::new(&scene_cfg(31), 1, FastClipScene::init).unwrap();
        h.engine.clips.dir = out_dir("fast_clips_long_window");
        h.engine.keep_clips(12); // 720 ticks -> interval 300, max_checkpoints 4
        for tick in 0..1550u64 {
            drive_input(&mut h, tick);
            h.step();
        }
        assert_eq!(h.engine.checkpoint_count(), 4);
        assert!(h.engine.input_log_len() < 1200, "12s window input log must prune cleanly: {}", h.engine.input_log_len());
        h.engine.save_clip(12.0).expect("12s save_clip after pruning must succeed");
        assert!(h.engine.last_clip_used_checkpoint());
        let saved = h.engine.wait_for_clip().expect("clip result").expect("12s clip must succeed");
        assert_eq!(saved.frames, 360);

        // Save, load into a fresh engine with keep_clips(4), play 60 ticks, and save a clip immediately!
        let snap = h.engine.save_world().expect("save_world");
        let mut loaded = HeadlessGame::new(&scene_cfg(99), 1, FastClipScene::init).unwrap();
        loaded.engine.clips.dir = out_dir("fast_clips_after_load");
        loaded.engine.keep_clips(4);
        loaded.engine.load_world(&snap).expect("load_world");
        assert_eq!(loaded.engine.checkpoint_count(), 1, "load_world with GPU state seeds baseline checkpoint");
        for tick in 1550..1610u64 {
            drive_input(&mut loaded, tick);
            loaded.step();
        }
        loaded.engine.save_clip(1.0).expect("save_clip shortly after load_world must succeed");
        assert!(loaded.engine.last_clip_used_checkpoint());
        let after_load = loaded.engine.wait_for_clip().expect("clip result").expect("post-load clip must succeed");
        assert_eq!(after_load.frames, 30);
    }
}

#[test]
fn a_clip_of_a_held_rewind_that_reaches_before_its_checkpoint_matches_live_pixels() {
    // A held rewind restores snapshots from the game's rewind ring. A clip is drawn by a fresh
    // engine from a checkpoint; its ring holds only what it played since. So the checkpoint
    // must lie a ring's reach before the clip, or the rewind in the clip goes back less far.
    let mut h = HeadlessGame::new(&scene_cfg(7), 1, FastClipScene::init).unwrap();
    h.engine.setup(|e| e.keep_rewind(300));
    h.engine.clips.dir = out_dir("fast_clips_rewind");
    h.engine.keep_clips(4);
    let (play, held, after) = (900u64, 200u64, 60u64);
    let end = play + held + after;
    let first = end - 238;
    let mut live_frames = Vec::new();
    for tick in 0..end {
        drive_input(&mut h, tick);
        h.engine.input.set_key(Key::R, (play..play + held).contains(&tick));
        h.step();
        let at = h.engine.time.played();
        if at >= first && (at - first).is_multiple_of(2) {
            live_frames.push((at, h.engine.renderer.read_final()));
        }
    }
    assert_eq!(h.engine.time.played(), end);
    assert!(h.engine.time.tick < play - 100, "the rewind should have gone back past the checkpoints: at tick {}", h.engine.time.tick);
    h.engine.save_clip(4.0).expect("the clip must start");
    let clip = h.engine.wait_for_clip().expect("clip pending").expect("clip must succeed");
    assert_eq!(clip.frames, 120);
    for (idx, (at, (_, _, lpx))) in live_frames.iter().enumerate() {
        let (_, _, cpx) = read_png(&clip.folder.join(format!("{idx:04}.png")));
        let diffs = count_diff_pixels(lpx, &cpx);
        assert_eq!(diffs, 0, "clip frame {idx} (played {at}) differed from the live picture by {diffs} pixels");
    }
}

#[test]
fn turning_clips_off_stops_and_drops_their_checkpoints() {
    let mut h = HeadlessGame::new(&scene_cfg(7), 1, FastClipScene::init).unwrap();
    h.engine.keep_clips(4);
    for tick in 0..300 {
        drive_input(&mut h, tick);
        h.step();
    }
    assert!(h.engine.checkpoint_count() >= 1, "clips on keeps checkpoints");

    h.engine.keep_clips(0);
    assert_eq!(h.engine.checkpoint_count(), 0, "clips off drops the checkpoints they kept");
    h.engine.keep_rewind(600);
    for tick in 300..600 {
        drive_input(&mut h, tick);
        h.step();
    }
    assert_eq!(h.engine.checkpoint_count(), 0, "rewind alone takes no checkpoints");
}
