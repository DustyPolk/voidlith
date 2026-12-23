//! Hybrid compressed `.vlsave` / `.vlbug` container, fast `peek_header`, `Engine::save_game` /
//! `load_game`, and deferred `Ctx::save_game` / `load_game` tests.

use flate2::write::ZlibEncoder;
use flate2::{Compression, Crc};
use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::assets::SpriteSheet;
use voidlith::save::{FluidSave, GpuSave, PaintChunkSave, PaintSave, ParticlesSave, SAVE_FORMAT_VERSION, SaveKind, WorldSave, from_json, peek_header, to_json};
use voidlith::save::io::{FLAG_BUG_REPORT, FLAG_HAS_GAME_STATE, FLAG_HAS_GPU, decode_container, encode_container, peek_header_bytes};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_path(name: &str) -> PathBuf {
    let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    std::env::temp_dir().join(format!("voidlith-save-disk-{pid}-{id}")).join(name)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct DiskGameDto {
    score: u64,
    phase: u32,
    hero: Option<f64>,
}

#[derive(Clone)]
struct DiskGame {
    score: u64,
    phase: u32,
    hero: Option<ActorId>,
    pending_save: Option<PathBuf>,
    pending_load: Option<PathBuf>,
    seen_last_result: Option<Result<PathBuf, String>>,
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
const PATROL_SCRIPT: &str = r#"
return {
    spawn = function(a)
        a.vars.counter = 0
        a.vars.tag = true
    end,
    tick = function(a)
        a.vars.counter = (a.vars.counter or 0) + 1
        if (a.vars.counter % 11) == 0 then
            a.vx = -a.vx
        end
    end,
}
"#;

impl DiskGame {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.assets.add_sheet("hero", make_sheet(2, 100));
        let hero_sheet = ctx.assets.find("hero").unwrap();

        #[cfg(feature = "lua")]
        ctx.scripts.load_source("patrol", PATROL_SCRIPT).unwrap();

        // Terrain with rock, wood, sand, back wall, heat field, and explosion debris.
        {
            let t = ctx.world.create_terrain(96, 64, Vec2::ZERO, 10);
            t.generate_materials(|x, y| {
                if y >= 48 {
                    Some(([90, 88, 96, 255], Material::Rock))
                } else if y >= 42 && (16..48).contains(&x) {
                    Some(([140, 96, 52, 255], Material::Wood))
                } else if y >= 34 && y < 42 && (20..36).contains(&x) {
                    Some(([215, 190, 115, 255], Material::Sand))
                } else {
                    None
                }
            });
            t.generate_back(|x, y| (y >= 20 && (8..88).contains(&x)).then_some([42, 40, 52]));
            t.heat_circle(Vec2::new(30.0, 44.0), 5.0, 210);
        }

        // Two-layer tilemap.
        let solid = encode_cell(Some(Sprite::WHITE), 0, true);
        let decor = encode_cell(Some(Sprite::WHITE), 0, false);
        let mut cells_a = vec![0u32; 12 * 8];
        let mut cells_b = vec![0u32; 12 * 8];
        for tx in 0..12 {
            if tx % 2 == 0 {
                cells_a[2 * 12 + tx] = solid;
            }
            if tx % 3 == 0 {
                cells_b[1 * 12 + tx] = decor;
            }
        }
        ctx.world.add_tilemap(
            Vec2::ZERO,
            (12, 8),
            (8, 8),
            vec![
                LayerDesc { name: "solid".into(), layer: 12, cells: cells_a, ..Default::default() },
                LayerDesc { name: "decor".into(), layer: 14, cells: cells_b, opacity: 0.7, ..Default::default() },
            ],
            Vec::new(),
        );

        let hero_tag = ctx.actors.tag("hero");
        let actor = Actor {
            sheet: Some(hero_sheet),
            anim: ctx.assets.sheet(hero_sheet).all(),
            tags: hero_tag,
            vel: Vec2::new(0.4, 0.0),
            ..Actor::at(Vec2::new(28.0, 20.0))
        };
        #[cfg(feature = "lua")]
        let hero = ctx.spawn_scripted("patrol", actor);
        #[cfg(not(feature = "lua"))]
        let hero = ctx.actors.spawn(actor);

        DiskGame {
            score: 10,
            phase: 1,
            hero,
            pending_save: None,
            pending_load: None,
            seen_last_result: None,
            reject_version: None,
        }
    }
}

impl Game for DiskGame {

    fn update(&mut self, ctx: &mut Ctx) {
        self.seen_last_result = ctx.last_save_result().cloned();
        self.score += 3;
        if ctx.time.tick % 15 == 5 {
            self.phase += 1;
            let x = ctx.rng.range(16.0, 80.0);
            if let Some(t) = ctx.world.terrain.as_mut() {
                t.carve_circle(Vec2::new(x, 50.0), 3.0, |_| {});
                t.explode(Vec2::new(x, 48.0), 2.5, 180, |_| {});
            }
            let tx = ctx.rng.below(12) as i32;
            let map = &mut ctx.world.tilemaps[0];
            let next = if map.cell(0, tx, 2) == 0 { encode_cell(Some(Sprite::WHITE), 0, true) } else { 0 };
            map.set_cell(0, tx, 2, next);
        }
        if let Some(path) = self.pending_save.take() {
            ctx.save_game(path);
        }
        if let Some(path) = self.pending_load.take() {
            ctx.load_game(path);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(48.0, 32.0));
    }

    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        let dto = DiskGameDto {
            score: self.score,
            phase: self.phase,
            hero: self.hero.map(ActorId::to_number),
        };
        Ok(Some(to_json(&dto)?))
    }

    fn load_state(&mut self, game_version: &str, bytes: &[u8]) -> Result<(), String> {
        if let Some(bad) = &self.reject_version
            && game_version == bad
        {
            return Err(format!("game rejected incompatible save version '{game_version}'"));
        }
        let dto: DiskGameDto = from_json(bytes)?;
        self.score = dto.score;
        self.phase = dto.phase;
        self.hero = dto.hero.map(ActorId::from_number);
        Ok(())
    }
}

fn make_game(seed: u64, save_version: &str) -> HeadlessGame<DiskGame> {
    let mut cfg = Config::new("save-disk-test");
    cfg.seed = seed;
    cfg.save_version = save_version.into();
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 128, max_particles: 512, ..Default::default() };
    HeadlessGame::new(&cfg, 1, DiskGame::init).unwrap()
}

fn make_synthetic_gpu_save() -> GpuSave {
    GpuSave {
        particles: Some(ParticlesSave {
            capacity: 2048,
            max_streaks: 256,
            cursor: 417,
            streak_cursor: 19,
            live_chunks: vec![0xdead_beef, 0x0000_0003, 0x1234_5678, 0],
            raw_bytes: (0..4096u32).map(|i| ((i.wrapping_mul(37) ^ (i >> 3)) & 0xff) as u8).collect(),
        }),
        paint: Some(PaintSave {
            chunks: vec![
                PaintChunkSave {
                    layer: 2,
                    cx: -1,
                    cy: 3,
                    used: 999,
                    rgba: vec![0x11, 0x22, 0x33, 0xff].repeat(64),
                },
                PaintChunkSave {
                    layer: 5,
                    cx: 4,
                    cy: -2,
                    used: 1234,
                    rgba: (0..512u32).map(|i| (i % 251) as u8).collect(),
                },
            ],
        }),
        fluid: Some(FluidSave {
            size: (64, 48),
            scale: 2,
            origin: Some([-12.5, 4.25]),
            vel_bytes: (0..1024u32).map(|i| ((i * 13) & 0xff) as u8).collect(),
            dye_bytes: (0..2048u32).map(|i| ((i * 29 + 7) & 0xff) as u8).collect(),
            pressure_bytes: (0..512u32).map(|i| ((i * 5 + 3) & 0xff) as u8).collect(),
            vel_format: 1,
            dye_format: 2,
            pressure_format: 3,
        }),
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut c = Crc::new();
    c.update(bytes);
    c.sum()
}

#[test]
fn resave_roundtrip_with_cpu_and_synthetic_gpu_blobs_and_peek_header() {
    let mut orig = make_game(77, "game-v2.4");
    for _ in 0..95 {
        orig.engine.tick();
    }
    let mut save = orig.engine.save_world_cpu().expect("save_world_cpu");
    assert!(save.cpu.world.terrain.is_some(), "terrain must be present");
    assert!(!save.cpu.world.tilemaps.is_empty(), "tilemaps must be present");
    assert!(save.game_state.is_some(), "game state must be present");
    save.gpu = Some(make_synthetic_gpu_save());

    let path = temp_path("nested/slot1.vlsave");
    save.write_file(&path).expect("write_file must succeed");
    assert!(path.exists(), ".vlsave file must exist");
    assert!(!path.with_file_name("slot1.vlsave.tmp").exists(), "atomic write must leave no .tmp file");

    let raw_bytes = std::fs::read(&path).expect("read written bytes");
    let hdr = peek_header(&path).expect("peek_header must succeed");
    let hdr_bytes = peek_header_bytes(&raw_bytes).expect("peek_header_bytes must succeed");
    assert_eq!(hdr, hdr_bytes);
    assert_eq!(hdr.kind, SaveKind::WorldSave);
    assert_eq!(hdr.format_version, SAVE_FORMAT_VERSION);
    assert_eq!(hdr.tick, save.tick());
    assert_eq!(hdr.played, save.played());
    assert_eq!(hdr.game_version, "game-v2.4");
    assert_eq!(hdr.flags, FLAG_HAS_GPU | FLAG_HAS_GAME_STATE);
    assert!(hdr.has_gpu());
    assert!(hdr.has_game_state());
    assert!(!hdr.is_bug_report());

    // Prove peek_header does NOT decompress or validate the payload: scramble bytes after the header.
    let mut scrambled = raw_bytes.clone();
    let payload_start = 34 + "game-v2.4".len();
    for b in &mut scrambled[payload_start..] {
        *b ^= 0xff;
    }
    let scrambled_path = temp_path("scrambled_payload.vlsave");
    std::fs::create_dir_all(scrambled_path.parent().unwrap()).unwrap();
    std::fs::write(&scrambled_path, &scrambled).unwrap();
    let peeked_scrambled = peek_header(&scrambled_path).expect("peek_header must ignore corrupted payload");
    assert_eq!(peeked_scrambled, hdr);
    assert!(WorldSave::read_file(&scrambled_path).is_err(), "full read must reject corrupted payload");

    // Full decode must equal original WorldSave exactly (CPU + terrain + tilemaps + synthetic GPU + game state).
    let read = WorldSave::read_file(&path).expect("read_file must succeed");
    assert_eq!(read, save, "decoded WorldSave must match original identically");

    // Save real CPU+GPU state via Engine::save_game and load into a fresh HeadlessGame engine,
    // verifying state_hash matches over 120 subsequent ticks.
    let real_path = temp_path("nested/slot1_real.vlsave");
    orig.engine.save_game(&real_path).expect("Engine::save_game must succeed");
    let mut fresh = make_game(999, "game-v2.4");
    fresh.engine.load_game(&real_path).expect("Engine::load_game from disk save must succeed");
    assert_eq!(fresh.engine.state_hash(), orig.engine.state_hash());
    assert_eq!(fresh.engine.game.score, orig.engine.game.score);
    assert_eq!(fresh.engine.game.phase, orig.engine.game.phase);
    assert_eq!(fresh.engine.game.hero, orig.engine.game.hero);

    for t in 0..120 {
        orig.engine.tick();
        fresh.engine.tick();
        assert_eq!(fresh.engine.state_hash(), orig.engine.state_hash(), "state_hash diverged at +{t}");
        assert_eq!(fresh.engine.game.score, orig.engine.game.score);
        assert_eq!(fresh.engine.game.phase, orig.engine.game.phase);
    }

    let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    let _ = std::fs::remove_dir_all(real_path.parent().unwrap().parent().unwrap());
    let _ = std::fs::remove_dir_all(scrambled_path.parent().unwrap());
}

#[test]
fn deferred_ctx_save_and_load_game_execute_at_tick_end() {
    let mut game = make_game(123, "deferred-v1");
    for _ in 0..30 {
        game.step();
    }

    let save_path = temp_path("deferred/slot.vlsave");
    assert!(game.engine.last_save_result().is_none());

    // Queue ctx.save_game inside Game::update, step once via HeadlessGame::step (Engine::advance).
    game.engine.game.pending_save = Some(save_path.clone());
    game.step();

    assert_eq!(game.engine.last_save_result(), Some(&Ok(save_path.clone())));
    assert!(save_path.exists(), "deferred ctx.save_game must write file at tick end");

    let saved_tick = game.engine.time.tick;
    let saved_played = game.engine.time.played();
    let saved_score = game.engine.game.score;
    let saved_phase = game.engine.game.phase;
    let saved_hash = game.engine.state_hash();

    let hdr = peek_header(&save_path).expect("peek_header on deferred save");
    assert_eq!(hdr.tick, saved_tick);
    assert_eq!(hdr.played, saved_played);
    assert_eq!(hdr.game_version, "deferred-v1");

    // Advance and mutate state for 40 ticks; next tick's update should also see last_save_result via ctx.
    game.step();
    assert_eq!(game.engine.game.seen_last_result, Some(Ok(save_path.clone())));
    for _ in 0..39 {
        game.step();
    }
    assert!(game.engine.time.tick > saved_tick);
    assert!(game.engine.game.score > saved_score);
    assert_ne!(game.engine.state_hash(), saved_hash);

    // Queue ctx.load_game inside Game::update, step once, assert state reverted cleanly to saved tick.
    game.engine.game.pending_load = Some(save_path.clone());
    game.step();

    assert_eq!(game.engine.last_save_result(), Some(&Ok(save_path.clone())));
    assert_eq!(game.engine.time.tick, saved_tick);
    assert_eq!(game.engine.time.played(), saved_played);
    assert_eq!(game.engine.game.score, saved_score);
    assert_eq!(game.engine.game.phase, saved_phase);
    assert_eq!(game.engine.state_hash(), saved_hash);

    // Verify Engine::tick also drains deferred requests cleanly.
    let tick_save_path = temp_path("deferred/from_tick.vlsave");
    game.engine.game.pending_save = Some(tick_save_path.clone());
    game.engine.tick();
    assert_eq!(game.engine.last_save_result(), Some(&Ok(tick_save_path.clone())));
    assert!(tick_save_path.exists());

    let _ = std::fs::remove_dir_all(save_path.parent().unwrap().parent().unwrap());
    let _ = std::fs::remove_dir_all(tick_save_path.parent().unwrap().parent().unwrap());
}

#[test]
fn corrupt_truncated_bad_magic_wrong_version_and_crc_refused_atomically() {
    let mut game = make_game(55, "strict-v1");
    for _ in 0..50 {
        game.engine.tick();
    }

    let valid_path = temp_path("valid.vlsave");
    game.engine.save_game(&valid_path).expect("save_game must succeed");
    let valid_bytes = std::fs::read(&valid_path).unwrap();

    // Advance further so live state differs markedly from valid_path; every failed load below
    // MUST leave this exact live state untouched.
    for _ in 0..25 {
        game.engine.tick();
    }
    let live_tick = game.engine.time.tick;
    let live_score = game.engine.game.score;
    let live_hash = game.engine.state_hash();

    let assert_live_untouched = |g: &HeadlessGame<DiskGame>, case: &str| {
        assert_eq!(g.engine.time.tick, live_tick, "{case}: tick mutated on failed load");
        assert_eq!(g.engine.game.score, live_score, "{case}: game state mutated on failed load");
        assert_eq!(g.engine.state_hash(), live_hash, "{case}: engine state mutated on failed load");
    };

    let bad_dir = temp_path("corrupt_cases");
    std::fs::create_dir_all(&bad_dir).unwrap();

    let mut run_bad_bytes = |name: &str, bytes: &[u8]| {
        let p = bad_dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        let mem_err = WorldSave::from_bytes(bytes).expect_err(&format!("{name}: from_bytes must fail"));
        assert!(!mem_err.is_empty());
        let load_err = game.engine.load_game(&p).expect_err(&format!("{name}: load_game must fail"));
        assert!(!load_err.is_empty());
        assert!(matches!(game.engine.last_save_result(), Some(Err(_))), "{name}: last_save_result must record Err");
        assert_live_untouched(&game, name);
    };

    // 1. Wrong magic
    let mut bad_magic = valid_bytes.clone();
    bad_magic[0..4].copy_from_slice(b"NOPE");
    assert!(peek_header_bytes(&bad_magic).is_err());
    run_bad_bytes("bad_magic.vlsave", &bad_magic);

    // 2. Wrong format_version (99)
    let mut bad_ver = valid_bytes.clone();
    bad_ver[4..8].copy_from_slice(&99u32.to_le_bytes());
    let peek_bad_ver = peek_header_bytes(&bad_ver).expect("peek_header reads header version for inspection");
    assert_eq!(peek_bad_ver.format_version, 99);
    run_bad_bytes("bad_version.vlsave", &bad_ver);

    // 3. Flipped byte in compressed payload -> CRC32 mismatch
    let mut flipped = valid_bytes.clone();
    let mid = flipped.len() - 1;
    flipped[mid] ^= 0x40;
    run_bad_bytes("crc_mismatch.vlsave", &flipped);

    // 4. Truncated headers
    run_bad_bytes("trunc_empty.vlsave", &[]);
    run_bad_bytes("trunc_3.vlsave", &valid_bytes[..3]);
    run_bad_bytes("trunc_20.vlsave", &valid_bytes[..20]);
    run_bad_bytes("trunc_ver.vlsave", &valid_bytes[..36]);
    assert!(peek_header_bytes(&valid_bytes[..20]).is_err());
    assert!(peek_header_bytes(&valid_bytes[..36]).is_err());

    // 5. Truncated zlib stream (both raw truncation AND with recomputed CRC32!)
    let header_len = 34 + "strict-v1".len();
    let mut trunc_zlib = valid_bytes[..header_len + 10].to_vec();
    run_bad_bytes("trunc_zlib_raw.vlsave", &trunc_zlib);
    let recomputed = crc32(&trunc_zlib[header_len..]);
    trunc_zlib[28..32].copy_from_slice(&recomputed.to_le_bytes());
    run_bad_bytes("trunc_zlib_valid_crc.vlsave", &trunc_zlib);

    // 6. Oversized corrupt section length inside a validly compressed + valid-CRC container
    let mut forged_payload = Vec::new();
    forged_payload.extend_from_slice(b"META");
    forged_payload.extend_from_slice(&(u64::MAX - 16).to_le_bytes());
    forged_payload.extend_from_slice(b"{}");
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&forged_payload).unwrap();
    let compressed_forged = enc.finish().unwrap();
    let mut oversized_sec = valid_bytes[..header_len].to_vec();
    let forged_crc = crc32(&compressed_forged);
    oversized_sec[28..32].copy_from_slice(&forged_crc.to_le_bytes());
    oversized_sec.extend_from_slice(&compressed_forged);
    run_bad_bytes("oversized_section.vlsave", &oversized_sec);

    // 7. Game::load_state version rejection leaves live engine untouched
    game.engine.game.reject_version = Some("strict-v1".into());
    let ver_err = game.engine.load_game(&valid_path).expect_err("game_version rejection must fail load_game");
    assert!(ver_err.contains("strict-v1"), "unexpected error: {ver_err}");
    assert!(matches!(game.engine.last_save_result(), Some(Err(_))));
    assert_live_untouched(&game, "game_version_rejection");

    let _ = std::fs::remove_dir_all(valid_path.parent().unwrap());
    let _ = std::fs::remove_dir_all(bad_dir.parent().unwrap());
}

#[test]
fn extra_sections_roundtrip_for_rebug_container() {
    let mut game = make_game(314, "bug-test-v1");
    for _ in 0..40 {
        game.engine.tick();
    }
    let mut save = game.engine.save_world_cpu().expect("save_world_cpu");
    save.gpu = Some(make_synthetic_gpu_save());

    let inpt_bytes: Vec<u8> = (0..256u32).map(|i| ((i * 19 + 5) & 0xff) as u8).collect();
    let diag_bytes = br#"{"adapter":"test-gpu","errors":["shader warning"]}"#.to_vec();

    let encoded = encode_container(SaveKind::BugReport, &save, &[(*b"INPT", &inpt_bytes), (*b"DIAG", &diag_bytes)]).expect("encode_container BugReport must succeed");

    let bug_path = temp_path("bugs/bug-001.vlbug");
    std::fs::create_dir_all(bug_path.parent().unwrap()).unwrap();
    std::fs::write(&bug_path, &encoded).unwrap();

    let hdr = peek_header(&bug_path).expect("peek_header on .vlbug");
    assert_eq!(hdr.kind, SaveKind::BugReport);
    assert_eq!(hdr.format_version, SAVE_FORMAT_VERSION);
    assert_eq!(hdr.tick, save.tick());
    assert_eq!(hdr.played, save.played());
    assert_eq!(hdr.game_version, "bug-test-v1");
    assert_ne!(hdr.flags & FLAG_BUG_REPORT, 0);
    assert!(hdr.is_bug_report());
    assert!(hdr.has_gpu());
    assert!(hdr.has_game_state());

    // WorldSave::from_bytes must refuse a .vlbug file.
    assert!(WorldSave::from_bytes(&encoded).is_err(), "WorldSave::from_bytes must refuse SaveKind::BugReport");

    // decode_container(SaveKind::BugReport) restores WorldSave + INPT + DIAG identically.
    let (decoded_hdr, decoded_save, extras) = decode_container(&encoded, SaveKind::BugReport).expect("decode_container BugReport must succeed");
    assert_eq!(decoded_hdr, hdr);
    assert_eq!(decoded_save, save);
    assert_eq!(extras.len(), 2);
    assert_eq!(extras[0], (*b"INPT", inpt_bytes));
    assert_eq!(extras[1], (*b"DIAG", diag_bytes));

    // Reserved core section tags must be rejected as extra sections.
    let collide = encode_container(SaveKind::BugReport, &save, &[(*b"META", b"nope")]);
    assert!(collide.is_err(), "colliding extra section tag must be rejected");

    let _ = std::fs::remove_dir_all(bug_path.parent().unwrap().parent().unwrap());
}
