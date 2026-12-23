//! Visuals-only GPU state readback, upload, and non-blocking async staging integration tests
//! for `WorldSave` (ADR-0004).

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::gfx::LayerCfg;
use voidlith::gfx::fluid::{FluidLook, FluidSettings};
use voidlith::gfx::paint::{Paint, PaintMode};
use voidlith::gfx::particles::{Burst, ParticleKind, Spawn};
use voidlith::save::{FluidSave, GpuSave, PaintChunkSave, PaintSave, ParticlesSave, from_json, to_json};
use serde::{Deserialize, Serialize};

const TERRAIN_LAYER: u8 = 10;
const SPRITE_LAYER: u8 = 11;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct SceneDto {
    step_count: u32,
    cam_x: f32,
}

#[derive(Clone)]
struct GpuSceneGame {
    step_count: u32,
    cam_x: f32,
    platform: Sprite,
    scorch: Sprite,
    decal: Sprite,
    tint_wash: Sprite,
}

fn make_solid_sprite(gfx: &mut Renderer, w: u32, h: u32, rgba: [u8; 4], pivot: (i32, i32)) -> Sprite {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        px.extend_from_slice(&rgba);
    }
    gfx.sprite_from_rgba(w, h, &px, pivot)
}

impl GpuSceneGame {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.gfx.set_layer(TERRAIN_LAYER, LayerCfg { paint: 1, ..Default::default() });
        ctx.gfx.set_layer(SPRITE_LAYER, LayerCfg { paint: 1, ..Default::default() });

        ctx.gfx.settings.lighting = true;
        ctx.gfx.settings.ambient = Color::linear(0.14, 0.16, 0.22);
        ctx.gfx.settings.sky_top = Color::linear(0.05, 0.08, 0.16);
        ctx.gfx.settings.sky_bottom = Color::linear(0.12, 0.16, 0.24);
        ctx.gfx.settings.bloom = 0.35;
        ctx.gfx.settings.bloom_threshold = 0.9;
        ctx.gfx.settings.fluid = Some(FluidSettings { half: false, iterations: 12, buoyancy: 0.08, keep_dye: 0.992, keep_velocity: 0.996, look: FluidLook::fire(), ..Default::default() });

        // Kind 0: glowing sparks (main ring, fluid-carried, bounces off terrain)
        ctx.gfx.particles.set_kind(
            0,
            ParticleKind { gravity: 0.08, drag: 0.015, bounce: 0.45, friction: 0.25, emissive: 2.0, fade_ticks: 24.0, collide: true, layer: 20, fluid: 0.35, ..Default::default() },
        );
        // Kind 1: glowing streak sparks (streak slice!)
        ctx.gfx.particles.set_kind(
            1,
            ParticleKind { gravity: 0.05, drag: 0.01, bounce: 0.3, friction: 0.2, emissive: 1.6, fade_ticks: 18.0, collide: true, layer: 22, streak: 4.5, fluid: 0.25, ..Default::default() },
        );
        // Kind 2: additive embers (Pass 9)
        ctx.gfx.particles.set_kind(
            2,
            ParticleKind { gravity: -0.02, drag: 0.02, emissive: 2.2, fade_ticks: 20.0, collide: false, layer: 24, fluid: 0.45, additive: true, ..Default::default() },
        );

        // Destructible terrain floor + central rock baffle so fluid and sparks interact with SDF
        let t = ctx.world.create_terrain(160, 96, Vec2::new(-16.0, -8.0), TERRAIN_LAYER);
        t.generate_materials(|x, y| {
            if y >= 76 {
                Some(([96, 92, 106, 255], Material::Rock))
            } else if (74..84).contains(&x) && (34..62).contains(&y) {
                Some(([110, 98, 92, 255], Material::Rock))
            } else {
                None
            }
        });

        // Warm cave light
        ctx.lights.place(Light::point(Vec2::new(64.0, 40.0), 72.0).color(Color::hex(0xffcc88)).intensity(1.3));

        let platform = make_solid_sprite(ctx.gfx, 36, 12, [140, 145, 160, 255], (0, 0));
        let scorch = make_solid_sprite(ctx.gfx, 10, 10, [255, 255, 255, 255], (5, 5));
        let decal = make_solid_sprite(ctx.gfx, 8, 8, [220, 60, 40, 255], (4, 4));
        let tint_wash = make_solid_sprite(ctx.gfx, 12, 12, [255, 255, 255, 255], (6, 6));

        GpuSceneGame { step_count: 0, cam_x: 64.0, platform, scorch, decal, tint_wash }
    }
}

impl Game for GpuSceneGame {

    fn update(&mut self, ctx: &mut Ctx) {
        self.step_count += 1;
        let t = self.step_count;

        // Gentle deterministic camera drift to also verify FluidSave.origin camera-shift continuity.
        if t % 12 == 0 {
            self.cam_x = 64.0 + ((t / 12) % 5) as f32 - 2.0;
        }

        // Emit fluid fire/smoke plume and swirl impulse every tick
        ctx.gfx.fluid_emit(Vec2::new(42.0, 58.0), [1.1, 0.95, 0.0, 0.0], 7.0);
        ctx.gfx.fluid_impulse(Vec2::new(42.0, 58.0), Vec2::new(0.18, -0.32), 14.0);

        // Spawn main-ring sparks, streak sparks, and additive embers deterministically
        for _ in 0..3 {
            let vx = ctx.rng.range(-1.4, 1.4);
            let vy = ctx.rng.range(-2.2, -0.6);
            ctx.gfx.particles.spawn(Spawn { pos: Vec2::new(42.0, 54.0), vel: Vec2::new(vx, vy), rgb: [255, 185, 65], life: 75.0, kind: 0 });
        }
        if t % 2 == 0 {
            let vx = ctx.rng.range(-1.8, 1.8);
            let vy = ctx.rng.range(-2.5, -1.0);
            ctx.gfx.particles.spawn(Spawn { pos: Vec2::new(82.0, 50.0), vel: Vec2::new(vx, vy), rgb: [90, 200, 255], life: 60.0, kind: 1 });
        }
        if t % 3 == 0 {
            ctx.gfx.particles.spawn(Spawn {
                pos: Vec2::new(42.0 + ctx.sim.rng.range(-6.0, 6.0), 56.0),
                vel: Vec2::new(ctx.sim.rng.range(-0.3, 0.3), -0.4),
                rgb: [255, 120, 40],
                life: 55.0,
                kind: 2,
            });
        }
        if t % 25 == 5 {
            ctx.gfx.burst(Burst::new(Vec2::new(64.0, 32.0), 16).kind(0).speed(0.5, 1.6).life(35.0, 65.0).rgb([255, 220, 120]).seed(t));
        }

        // Stamp persistent paint scorch marks & decals on terrain and sprite platform
        if t == 4 || t == 16 || t == 80 || t == 180 {
            let ox = ((t as f32 * 7.0) % 60.0) + 18.0;
            ctx.gfx.paint(1, Paint::sprite(self.scorch, Vec2::new(ox, 68.0)).mode(PaintMode::Darken).strength(0.65));
            ctx.gfx.paint(1, Paint::sprite(self.decal, Vec2::new(26.0 + (t as f32 % 18.0), 42.0)));
        }
        if t == 10 {
            // Also stamp across chunk boundary x = 0 so negative chunk coords (-1, 0) are allocated!
            ctx.gfx.paint(1, Paint::sprite(self.decal, Vec2::new(-2.0, 68.0)));
            ctx.gfx.paint(1, Paint::sprite(self.tint_wash, Vec2::new(26.0, 42.0)).mode(PaintMode::Tint).color(Color::rgb8(60, 180, 220)));
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(self.cam_x, 36.0));
        frame.sprite(self.platform, Vec2::new(14.0, 38.0)).layer(SPRITE_LAYER);
    }

    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(Some(to_json(&SceneDto { step_count: self.step_count, cam_x: self.cam_x })?))
    }

    fn load_state(&mut self, _game_version: &str, bytes: &[u8]) -> Result<(), String> {
        let dto: SceneDto = from_json(bytes)?;
        self.step_count = dto.step_count;
        self.cam_x = dto.cam_x;
        Ok(())
    }
}

#[derive(Clone)]
struct IdleGame;

impl IdleGame {
    fn init(_ctx: &mut Ctx) -> Self {
        IdleGame
    }
}

impl Game for IdleGame {
    fn update(&mut self, _ctx: &mut Ctx) {}
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
    }
}

fn scene_cfg(seed: u64) -> Config {
    let mut cfg = Config::new("gpu-save-test");
    cfg.seed = seed;
    cfg.save_version = "gpu-v1".into();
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

fn idle_cfg() -> Config {
    let mut cfg = Config::new("gpu-idle-test");
    cfg.gfx = GfxConfig {
        virtual_size: (64, 36),
        guard: 8,
        max_sprites: 64,
        max_particles: 1024,
        max_streaks: 256,
        max_paint_chunks: 8,
        ..Default::default()
    };
    cfg
}

fn count_diff_pixels(a: &[u8], b: &[u8]) -> usize {
    a.chunks_exact(4).zip(b.chunks_exact(4)).filter(|(pa, pb)| pa != pb).count()
}

#[test]
fn particles_paint_and_fluid_save_load_matches_300_frames_pixel_for_pixel() {
    let mut orig = HeadlessGame::new(&scene_cfg(42), 1, GpuSceneGame::init).unwrap();

    // Run ~30 frames to populate active main + streak + additive particles, paint chunks, and fluid plume.
    for _ in 0..30 {
        orig.step();
    }

    assert!(!orig.engine.renderer.read_particles().is_empty(), "expected live GPU particles before save");
    let fluid_before = orig.engine.renderer.read_fluid().expect("expected active fluid before save");
    let dye_sum: f32 = fluid_before.dye.iter().map(|d| d[0]).sum();
    assert!(dye_sum > 1.0, "expected visible fluid dye before save, got {dye_sum}");

    let save = orig.engine.save_world().expect("save_world must succeed");
    assert!(save.has_gpu(), "save_world must attach GpuSave");
    let gpu = save.gpu.as_ref().unwrap();
    assert!(gpu.particles.is_some(), "expected ParticlesSave");
    let paint = gpu.paint.as_ref().expect("expected PaintSave");
    assert!(paint.chunks.len() >= 2, "expected multiple paint chunks including negative chunk coord, got {}", paint.chunks.len());
    assert!(gpu.fluid.is_some(), "expected FluidSave");

    // Load into a brand-new HeadlessGame engine with a different initial seed.
    let mut restored = HeadlessGame::new(&scene_cfg(999), 1, GpuSceneGame::init).unwrap();
    restored.engine.load_world(&save).expect("load_world into fresh engine must succeed");

    assert_eq!(restored.engine.state_hash(), orig.engine.state_hash(), "state_hash matches immediately after load");
    assert_eq!(restored.engine.renderer.read_particles(), orig.engine.renderer.read_particles(), "GPU particles match immediately after load");

    // Run both engines for 300 frames and verify exact state_hash every tick and pixel-for-pixel final image parity!
    let sample_frames = [1usize, 2, 10, 30, 60, 150, 300];
    for frame in 1..=300 {
        orig.step();
        restored.step();
        assert_eq!(restored.engine.state_hash(), orig.engine.state_hash(), "state_hash diverged at post-load frame {frame}");
        if sample_frames.contains(&frame) {
            let (ow, oh, opx) = orig.engine.renderer.read_final();
            let (rw, rh, rpx) = restored.engine.renderer.read_final();
            assert_eq!((rw, rh), (ow, oh));
            let diffs = count_diff_pixels(&opx, &rpx);
            assert_eq!(diffs, 0, "post-load frame {frame} had {diffs} differing pixels out of {}", ow * oh);
        }
    }

    // Loading a CPU-only save (gpu: None) clears stale GPU simulation visuals cleanly.
    let cpu_only = orig.engine.save_world_cpu().expect("save_world_cpu");
    assert!(!cpu_only.has_gpu());
    restored.engine.load_world(&cpu_only).expect("load CPU-only save");
    assert!(restored.engine.renderer.read_particles().is_empty(), "CPU-only load must clear stale particles");
    assert!(restored.engine.renderer.read_fluid().is_none(), "CPU-only load must clear stale fluid");
}

#[test]
fn async_gpu_readback_matches_sync_without_blocking() {
    let mut orig = HeadlessGame::new(&scene_cfg(77), 1, GpuSceneGame::init).unwrap();
    for _ in 0..30 {
        orig.step();
    }

    // Capture CPU save + synchronous GPU save at tick 30.
    let mut cpu_save = orig.engine.save_world_cpu().expect("save_world_cpu");
    let sync_gpu = orig.engine.renderer.save_gpu_state();
    assert!(sync_gpu.particles.is_some());
    assert!(sync_gpu.paint.is_some());
    assert!(sync_gpu.fluid.is_some());

    // Start non-blocking async readback at the exact same state.
    let token = orig.engine.renderer.begin_gpu_save().expect("begin_gpu_save must start");
    assert!(orig.engine.renderer.has_pending_gpu_save());
    // Concurrent begin_gpu_save while one is in flight must return None.
    assert_eq!(orig.engine.renderer.begin_gpu_save(), None, "second begin_gpu_save while in flight must return None");

    // Advance/render subsequent frames while polling non-blockingly until the async readback finishes.
    let mut completed = None;
    for _ in 0..120 {
        if let Some(res) = orig.engine.renderer.poll_gpu_save() {
            completed = Some(res);
            break;
        }
        orig.step();
    }
    let (got_token, async_gpu) = completed.expect("async GPU readback did not complete within 120 frames");
    assert_eq!(got_token, token);
    assert!(!orig.engine.renderer.has_pending_gpu_save());

    // Async readback must match synchronous save_gpu_state byte-for-byte!
    assert_eq!(async_gpu, sync_gpu, "async GPU readback must equal synchronous save_gpu_state");

    // Verify restoring the async-captured WorldSave produces pixel-identical frames to a sync restore.
    let mut sync_world = cpu_save.clone();
    sync_world.gpu = Some(sync_gpu);
    cpu_save.gpu = Some(async_gpu);

    let mut from_sync = HeadlessGame::new(&scene_cfg(101), 1, GpuSceneGame::init).unwrap();
    let mut from_async = HeadlessGame::new(&scene_cfg(202), 1, GpuSceneGame::init).unwrap();
    from_sync.engine.load_world(&sync_world).expect("load sync save");
    from_async.engine.load_world(&cpu_save).expect("load async save");

    for frame in 1..=30 {
        from_sync.step();
        from_async.step();
        if frame == 1 || frame == 15 || frame == 30 {
            assert_eq!(
                from_async.engine.renderer.read_final(),
                from_sync.engine.renderer.read_final(),
                "async-restored frame {frame} must be pixel-identical to sync-restored frame"
            );
        }
    }

    // Trigger a second async readback to verify staging buffer reuse without leaks or errors.
    let token2 = orig.engine.renderer.begin_gpu_save().expect("second begin_gpu_save must succeed");
    assert_ne!(token2, token);
    let mut completed2 = None;
    for _ in 0..120 {
        if let Some(res) = orig.engine.renderer.poll_gpu_save() {
            completed2 = Some(res);
            break;
        }
        orig.step();
    }
    let (got_token2, async_gpu2) = completed2.expect("second async readback must complete");
    assert_eq!(got_token2, token2);
    assert!(async_gpu2.particles.is_some());
    assert!(async_gpu2.fluid.is_some());
}

#[test]
fn idle_gpu_state_skips_staging_and_produces_empty_blobs() {
    let mut idle = HeadlessGame::new(&idle_cfg(), 1, IdleGame::init).unwrap();
    idle.step();

    // Zero staging buffers allocated before any GPU save (rule R9).
    assert!(!idle.engine.renderer.has_gpu_save_staging());

    let sync_gpu = idle.engine.renderer.save_gpu_state();
    assert!(sync_gpu.particles.is_none(), "idle particles must be None");
    assert!(sync_gpu.paint.is_none(), "idle paint must be None");
    assert!(sync_gpu.fluid.is_none(), "idle fluid must be None");
    assert!(!idle.engine.renderer.has_gpu_save_staging());

    // Async readback when idle completes immediately with zero staging allocation and zero GPU submission.
    let tok = idle.engine.renderer.begin_gpu_save().expect("idle begin_gpu_save starts");
    assert!(!idle.engine.renderer.has_gpu_save_staging(), "idle async readback must not allocate staging buffer");
    let (got_tok, async_gpu) = idle.engine.renderer.poll_gpu_save().expect("idle async readback completes immediately");
    assert_eq!(got_tok, tok);
    assert_eq!(async_gpu, GpuSave::default());

    // Rule R10: invalid GpuSave blobs are refused atomically without mutating live GPU state.
    let mut active = HeadlessGame::new(&scene_cfg(13), 1, GpuSceneGame::init).unwrap();
    for _ in 0..15 {
        active.step();
    }
    let valid_save = active.engine.save_world().expect("valid active save");
    let valid_gpu = valid_save.gpu.as_ref().unwrap().clone();
    let before_hash = active.engine.state_hash();
    let before_particles = active.engine.renderer.read_particles();
    let before_fluid = active.engine.renderer.read_fluid().unwrap();

    let assert_gpu_refused = |game: &mut HeadlessGame<GpuSceneGame>, bad_gpu: GpuSave, label: &str| {
        assert!(game.engine.renderer.load_gpu_state(&bad_gpu).is_err(), "{label}: load_gpu_state must fail");
        let mut bad_world = valid_save.clone();
        bad_world.gpu = Some(bad_gpu);
        assert!(game.engine.load_world(&bad_world).is_err(), "{label}: load_world must fail");
        assert_eq!(game.engine.state_hash(), before_hash, "{label}: state_hash mutated on failure");
        assert_eq!(game.engine.renderer.read_particles(), before_particles, "{label}: particles mutated on failure");
        let after_fluid = game.engine.renderer.read_fluid().unwrap();
        assert_eq!(after_fluid.dye, before_fluid.dye, "{label}: fluid dye mutated on failure");
        assert_eq!(after_fluid.velocity, before_fluid.velocity, "{label}: fluid velocity mutated on failure");
    };

    // 1. Truncated particle buffer bytes
    {
        let mut bad = valid_gpu.clone();
        bad.particles.as_mut().unwrap().raw_bytes.truncate(64);
        assert_gpu_refused(&mut active, bad, "truncated particles raw_bytes");
    }
    // 2. Out-of-range particle cursor
    {
        let mut bad = valid_gpu.clone();
        let p = bad.particles.as_mut().unwrap();
        p.cursor = p.capacity;
        assert_gpu_refused(&mut active, bad, "out-of-range particle cursor");
    }
    // 3. Mismatched particle capacity
    {
        let mut bad = valid_gpu.clone();
        bad.particles = Some(ParticlesSave { capacity: 128, max_streaks: 0, cursor: 0, streak_cursor: 0, live_chunks: vec![], raw_bytes: vec![0; 128 * 32] });
        assert_gpu_refused(&mut active, bad, "mismatched particle capacity");
    }
    // 4. Truncated paint chunk RGBA bytes
    {
        let mut bad = valid_gpu.clone();
        bad.paint.as_mut().unwrap().chunks[0].rgba.truncate(128);
        assert_gpu_refused(&mut active, bad, "truncated paint chunk rgba");
    }
    // 5. Invalid paint layer (0)
    {
        let mut bad = valid_gpu.clone();
        bad.paint = Some(PaintSave { chunks: vec![PaintChunkSave { layer: 0, cx: 0, cy: 0, used: 1, rgba: vec![0; 256 * 256 * 4] }] });
        assert_gpu_refused(&mut active, bad, "invalid paint layer 0");
    }
    // 6. Duplicate paint chunk key
    {
        let mut bad = valid_gpu.clone();
        let dup = bad.paint.as_ref().unwrap().chunks[0].clone();
        bad.paint.as_mut().unwrap().chunks.push(dup);
        assert_gpu_refused(&mut active, bad, "duplicate paint chunk key");
    }
    // 7. Truncated fluid velocity / dye / pressure bytes
    {
        let mut bad = valid_gpu.clone();
        bad.fluid.as_mut().unwrap().vel_bytes.pop();
        assert_gpu_refused(&mut active, bad, "truncated fluid vel_bytes");
    }
    {
        let mut bad = valid_gpu.clone();
        bad.fluid.as_mut().unwrap().dye_bytes.pop();
        assert_gpu_refused(&mut active, bad, "truncated fluid dye_bytes");
    }
    {
        let mut bad = valid_gpu.clone();
        bad.fluid.as_mut().unwrap().pressure_bytes.pop();
        assert_gpu_refused(&mut active, bad, "truncated fluid pressure_bytes");
    }
    // 8. Unsupported fluid format tag
    {
        let mut bad = valid_gpu.clone();
        bad.fluid.as_mut().unwrap().vel_format = 999;
        assert_gpu_refused(&mut active, bad, "unsupported fluid vel_format");
    }
    // 9. Mismatched fluid dimensions
    {
        let mut bad = valid_gpu.clone();
        bad.fluid = Some(FluidSave { size: (16, 16), scale: 1, origin: None, vel_bytes: vec![0; 16 * 16 * 8], dye_bytes: vec![0; 16 * 16 * 8], pressure_bytes: vec![0; 16 * 16 * 4], vel_format: 1, dye_format: 2, pressure_format: 3 });
        assert_gpu_refused(&mut active, bad, "mismatched fluid size");
    }
}
