//! World Saves written by an earlier format still load (SPEC.md section 15.2): a file written
//! by format 5, before Moving Solids were saved, is read as a world that never had one.

use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::save::{OLDEST_SAVE_FORMAT_VERSION, SAVE_FORMAT_VERSION, SaveKind, WorldSave};
use voidlith::sim::bubbles::BubbleShape;
use voidlith::save::io::{decode_container, encode_container, peek_header_bytes};

/// Hoppers on dug ground under a row of tiles, half of them in slow time. No Moving Solids.
#[derive(Clone)]
struct Quiet {
    hoppers: Vec<ActorId>,
}

impl Quiet {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(96, 64, Vec2::ZERO, 10).generate(|_, y| (y >= 40).then_some([120, 90, 60, 255]));
        let block = encode_cell(Some(Sprite::WHITE), 0, true);
        let cells = (0..12 * 8).map(|i| if i / 12 == 2 && i % 3 == 0 { block } else { 0 }).collect();
        ctx.world.add_tilemap(Vec2::ZERO, (12, 8), (8, 8), vec![LayerDesc { name: "blocks".into(), layer: 12, cells, ..Default::default() }], Vec::new());
        ctx.time.bubble(1, BubbleShape::Rect { min: Vec2::ZERO, max: Vec2::new(40.0, 64.0) }, 0.5);
        let hoppers = (0..4).filter_map(|i| ctx.actors.spawn(Actor::at(Vec2::new(12.0 + i as f32 * 22.0, 30.0)))).collect();
        Quiet { hoppers }
    }
}

impl Game for Quiet {

    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        for &id in &self.hoppers {
            let hop = ctx.rng.chance(0.08);
            let to = Vec2::new(ctx.rng.range(-1.5, 1.5), -ctx.rng.range(1.5, 3.0));
            if let Some(a) = ctx.actors.get_mut(id)
                && a.on_ground
            {
                a.vel = if hop { to } else { Vec2::new(a.vel.x * 0.8, a.vel.y) };
            }
        }
        if tick % 20 == 7 {
            let id = self.hoppers[ctx.rng.below(self.hoppers.len() as u32) as usize];
            if let Some(pos) = ctx.actors.get(id).map(|a| a.pos) {
                ctx.world.terrain.as_mut().unwrap().carve_circle(pos + Vec2::new(0.0, 3.0), 4.0, |_| {});
            }
        }
        if tick % 25 == 3 {
            let tx = ctx.rng.below(12) as i32;
            let map = &mut ctx.world.tilemaps[0];
            let cell = if map.cell(0, tx, 2) == 0 { encode_cell(Some(Sprite::WHITE), 0, true) } else { 0 };
            map.set_cell(0, tx, 2, cell);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(48.0, 32.0));
    }
}

fn quiet(seed: u64) -> HeadlessGame<Quiet> {
    let mut cfg = Config::new("quiet");
    cfg.seed = seed;
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 64, max_particles: 256, ..Default::default() };
    HeadlessGame::new(&cfg, 1, Quiet::init).unwrap()
}

const FORMAT5: &[u8] = include_bytes!("assets/saves/format5.vlsave");

#[test]
fn a_save_written_by_format_5_loads_resaves_as_format_6_and_plays_on() {
    let header = peek_header_bytes(FORMAT5).unwrap();
    assert_eq!(header.format_version, 5, "the fixture was written before Moving Solids were saved");
    let (_, read, _) = decode_container(FORMAT5, SaveKind::WorldSave).unwrap();
    assert_eq!((read.format_version, read.cpu.world.solids.is_none()), (5, true));

    let mut first = quiet(99);
    first.engine.load_world(&read).unwrap();
    assert_eq!(first.engine.time.tick, 150, "the engine is at the tick that was saved");
    for (slot, id) in first.engine.game.hoppers.iter().enumerate() {
        let saved = read.cpu.actors.slots[slot].1.as_ref().expect("the file holds the hopper");
        let live = first.engine.actors.get(*id).expect("the engine holds it too");
        assert_eq!([live.pos.x, live.pos.y], saved.pos, "hopper {slot} is where the file says");
    }
    assert!(first.engine.world.solids.is_empty());

    let resaved = first.engine.save_world_cpu().unwrap();
    assert_eq!(resaved.format_version, SAVE_FORMAT_VERSION);
    assert_eq!(resaved.cpu, read.cpu, "saved again, the world holds the same data as the file did");
    let mut second = quiet(5);
    second.engine.load_world(&resaved).unwrap();
    assert_eq!(second.engine.state_hash(), first.engine.state_hash());
    for tick in 0..120 {
        first.step();
        second.step();
        assert_eq!(second.engine.state_hash(), first.engine.state_hash(), "the re-saved world differs {tick} ticks on");
    }
}

#[test]
fn formats_older_than_5_and_newer_than_6_are_refused_by_load_world_and_by_the_disk_reader() {
    let (_, read, _) = decode_container(FORMAT5, SaveKind::WorldSave).unwrap();
    for version in [OLDEST_SAVE_FORMAT_VERSION - 1, SAVE_FORMAT_VERSION + 1] {
        let mut h = quiet(99);
        let before = h.engine.state_hash();
        let mut save = read.clone();
        save.format_version = version;
        let refused = h.engine.load_world(&save).unwrap_err();
        assert!(refused.contains("unsupported world save format version"), "version {version}: {refused}");
        assert_eq!(h.engine.state_hash(), before, "version {version}: a refused save changed the engine");

        let mut bytes = FORMAT5.to_vec();
        bytes[4..8].copy_from_slice(&version.to_le_bytes());
        let refused = decode_container(&bytes, SaveKind::WorldSave).unwrap_err();
        assert!(refused.contains("unsupported save format version"), "version {version}: {refused}");
        assert!(WorldSave::from_bytes(&bytes).is_err());
    }
    let written = encode_container(SaveKind::WorldSave, &quiet(1).engine.save_world_cpu().unwrap(), &[]).unwrap();
    assert_eq!(peek_header_bytes(&written).unwrap().format_version, SAVE_FORMAT_VERSION, "every save is written in the current format");
}

#[test]
fn a_world_with_no_solids_and_no_level_saves_a_file_that_differs_from_format_5_only_in_the_version() {
    let (_, read, _) = decode_container(FORMAT5, SaveKind::WorldSave).unwrap();
    let mut h = quiet(99);
    h.engine.load_world(&read).unwrap();
    let resaved = h.engine.save_world_cpu().unwrap();
    assert!(resaved.cpu.world.level.is_none() && resaved.cpu.world.solids.is_none());
    let bytes = encode_container(SaveKind::WorldSave, &resaved, &[]).unwrap();
    assert_eq!(peek_header_bytes(&bytes).unwrap().format_version, SAVE_FORMAT_VERSION);
    assert_eq!(payload(&bytes), payload(FORMAT5), "the data of a world with neither is the data format 5 wrote, byte for byte");
    let mut old_header = bytes[..34].to_vec();
    old_header[4..8].copy_from_slice(&5u32.to_le_bytes());
    assert_eq!(old_header[..28], FORMAT5[..28], "and the header differs in the version and the checksum of the compressed bytes only");
}

#[test]
fn format_6_save_without_waiting_blasts_field_loads_and_omits_empty_waiting_blasts() {
    let mut src = quiet(7);
    for _ in 0..40 {
        src.step();
    }
    let mut save = src.engine.save_world_cpu().unwrap();
    assert!(save.cpu.world.terrain.as_ref().unwrap().meta.waiting_blasts.is_empty());
    save.format_version = 6;

    let bytes = encode_container(SaveKind::WorldSave, &save, &[]).unwrap();
    assert_eq!(peek_header_bytes(&bytes).unwrap().format_version, 6);
    let raw_payload = payload(&bytes);
    assert!(
        !raw_payload.windows(b"waiting_blasts".len()).any(|w| w == b"waiting_blasts"),
        "empty waiting_blasts must be omitted from META JSON for format 5/6 compatibility"
    );

    let decoded = WorldSave::from_bytes(&bytes).unwrap();
    assert_eq!(decoded.format_version, 6);
    assert!(decoded.cpu.world.terrain.as_ref().unwrap().meta.waiting_blasts.is_empty());

    let mut loaded = quiet(99);
    loaded.engine.load_world(&decoded).unwrap();
    assert_eq!(loaded.engine.state_hash(), src.engine.state_hash());
    for tick in 0..60 {
        src.step();
        loaded.step();
        assert_eq!(loaded.engine.state_hash(), src.engine.state_hash(), "format 6 save diverged at tick {tick}");
    }
}

/// The bytes of a save's payload, uncompressed.
fn payload(file: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let game_version_len = u16::from_le_bytes([file[32], file[33]]) as usize;
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(&file[34 + game_version_len..]).read_to_end(&mut out).unwrap();
    out
}
