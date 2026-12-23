//! Pure-CPU and HeadlessGame integration tests:
//! extended Aseprite JSON Sidecar authoring (`SidecarBuilder`, extended `SheetEdit`),
//! PNG strip/grid packing (`pack_sheet`, `pack_png_strip`), and palette quantization
//! (`quantize_rgba`, `quantize_png`, `quantize_png_palette`).
#![cfg(feature = "aseprite")]

use voidlith::assets::{
    Anim, AnimDirection, LoadOpts, PackOpts, Pivot, Rect, SIDECAR_APP, SheetEdit, SheetId, SheetOrigin, SidecarBuilder, SidecarSlice, SidecarSliceKey, decode_png, decode_sheet_with, edit_sidecar,
    load_palette_colors, pack_png_strip, quantize_png_palette, quantize_png_with_palette_file, sidecar_path, write_png,
};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sidecar_authoring").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a 16x16 RGBA frame PNG: transparent border around a 12x12 panel/figure in `fill`
/// with a 4x4 center accent in `accent` (both deliberately slightly off-palette).
fn write_frame_png(path: &Path, fill: [u8; 3], accent: [u8; 3]) {
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for y in 2..14u32 {
        for x in 2..14u32 {
            let rgb = if (6..10).contains(&x) && (6..10).contains(&y) { accent } else { fill };
            let i = ((y * 16 + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    write_png(path, 16, 16, &rgba).unwrap();
}

#[test]
fn pure_cpu_pack_quantize_build_edit_and_round_trip() {
    let dir = scratch("pure_cpu_pipeline");
    let pal_path = dir.join("palette.hex");
    std::fs::write(&pal_path, "#181425\n#e43b44\n#3e8948\n#0095e9\n#feae34\n").unwrap();
    let pal_colors = load_palette_colors(&pal_path).unwrap();
    assert_eq!(pal_colors.len(), 5);

    // 1. Author 4 individual off-palette frame PNGs and pack them into a 2x2 grid with spacing.
    let raw_frames = [
        (dir.join("f0.png"), [230, 50, 60], [250, 180, 45]),
        (dir.join("f1.png"), [55, 145, 75], [250, 180, 45]),
        (dir.join("f2.png"), [10, 140, 235], [230, 50, 60]),
        (dir.join("f3.png"), [28, 22, 40], [55, 145, 75]),
    ];
    for (p, fill, accent) in &raw_frames {
        write_frame_png(p, *fill, *accent);
    }
    let paths: Vec<&Path> = raw_frames.iter().map(|(p, _, _)| p.as_path()).collect();
    let packed = pack_png_strip(&paths, PackOpts::strip().columns(2).spacing(2)).unwrap();
    assert_eq!((packed.width, packed.height), (34, 34));
    assert_eq!(packed.frame_size, (16, 16));
    assert_eq!((packed.columns, packed.rows), (2, 2));

    let raw_sheet = dir.join("hero_raw.png");
    packed.write_png(&raw_sheet).unwrap();

    // 2. Quantize packed PNG strictly onto the .hex palette while preserving transparency.
    let sheet_png = dir.join("hero.png");
    let (qw, qh) = quantize_png_with_palette_file(&raw_sheet, &sheet_png, &pal_path).unwrap();
    assert_eq!((qw, qh), (34, 34));
    let (_, _, qrgba) = decode_png(&sheet_png).unwrap();
    let mut transparent_count = 0usize;
    let mut opaque_count = 0usize;
    for px in qrgba.chunks_exact(4) {
        if px[3] == 0 {
            transparent_count += 1;
        } else {
            opaque_count += 1;
            assert!(pal_colors.contains(&[px[0], px[1], px[2]]), "opaque pixel {px:?} not in palette");
        }
    }
    assert!(transparent_count > 0 && opaque_count > 0);

    // 3. Build Sidecar directly from PackedSheet metadata with tags, slices, 9-slice, pivot, and events.
    let hitbox = SidecarSlice::keyed(
        "hitbox",
        vec![
            SidecarSliceKey::new(0, Rect { x: 2, y: 2, w: 12, h: 12 }),
            SidecarSliceKey::new(2, Rect { x: 4, y: 4, w: 8, h: 8 }).with_pivot(4, 4),
        ],
    )
    .with_data("melee");
    let hurtbox = SidecarSlice::new("hurtbox", Rect { x: 3, y: 2, w: 10, h: 12 });

    let sidecar_file = SidecarBuilder::from_packed("hero.png", &packed)
        .unwrap()
        .frame_durations([100, 100, 150, 80])
        .tag("idle", 0, 1)
        .tag_with("attack", 2, 3, AnimDirection::Forward, 1, Some("swing".into()))
        .pivot(8, 16)
        .slice(hitbox)
        .slice(hurtbox)
        .nine_slice("panel", Rect { x: 2, y: 2, w: 12, h: 12 }, Rect { x: 4, y: 4, w: 4, h: 4 })
        .frame_event(1, "step")
        .frame_event(2, "hit")
        .frame_event(2, "sparks")
        .write_for_png(&sheet_png)
        .unwrap();
    assert_eq!(sidecar_file, sidecar_path(&sheet_png));

    // 4. Round-trip decode on CPU and verify every field + CPU Anim playback.
    let loaded = decode_sheet_with(&sheet_png, LoadOpts::new(Pivot::TopLeft)).unwrap();
    assert_eq!(loaded.origin, SheetOrigin::Sidecar { app: SIDECAR_APP.into() });
    let d = loaded.decoded;
    assert_eq!(d.frame_count, 4);
    assert_eq!(d.durations_ms, vec![100, 100, 150, 80]);
    assert_eq!(d.events, vec![(1, "step".into()), (2, "hit".into()), (2, "sparks".into())]);
    assert_eq!(d.panels, vec![("panel".into(), [4, 4, 4], [4, 4, 4])]);

    let ids: Vec<Sprite> = (0..d.images.len()).map(|i| Sprite(i as u16)).collect();
    let sheet = d.sheet(&ids);
    assert_eq!(sheet.hitbox(0), Some(Rect { x: -6, y: -14, w: 12, h: 12 }));
    assert_eq!(sheet.hitbox(2), Some(Rect { x: -4, y: -12, w: 8, h: 8 }));
    assert_eq!(sheet.hurtbox(1), Some(Rect { x: -5, y: -14, w: 10, h: 12 }));
    assert_eq!(sheet.slices_named("hitbox").next().unwrap().data.as_deref(), Some("melee"));
    assert_eq!(sheet.slices_named("hitbox").next().unwrap().on(2).unwrap().pivot, Some((4, 4)));
    assert!(sheet.panel("panel").is_some());

    let mut atk = sheet.tag("attack");
    atk.tick(&sheet, 150.0);
    assert_eq!(atk.events(&sheet).collect::<Vec<_>>(), vec!["swing", "hit", "sparks"]);
    assert_eq!(atk.frame, 3);
    atk.tick(&sheet, 80.0);
    assert!(atk.finished());

    // 5. Edit existing Sidecar with extended SheetEdit variants and verify round-trip.
    let existing = std::fs::read_to_string(&sidecar_file).unwrap();
    let updated = edit_sidecar(
        &sheet_png,
        LoadOpts::default(),
        Some(&existing),
        &SheetEdit::AddSlice(SidecarSlice::new("hitbox", Rect { x: 0, y: 0, w: 4, h: 4 }).with_data("secondary")),
    )
    .unwrap()
    .unwrap();
    let updated = edit_sidecar(
        &sheet_png,
        LoadOpts::default(),
        Some(&updated),
        &SheetEdit::SetFrameEvent { frame: 3, event: Some("recover".into()) },
    )
    .unwrap()
    .unwrap();
    std::fs::write(&sidecar_file, &updated).unwrap();

    let reloaded = decode_sheet_with(&sheet_png, LoadOpts::default()).unwrap().decoded;
    assert_eq!(reloaded.slices.iter().filter(|s| s.name == "hitbox").count(), 2);
    assert_eq!(reloaded.events, vec![(1, "step".into()), (2, "hit".into()), (2, "sparks".into()), (3, "recover".into())]);
}

#[derive(Clone)]
struct AuthoringDemo {
    sheet: SheetId,
    anim: Anim,
    sprite: Sprite,
    panel: voidlith::gfx::panel::Panel,
    seen_events: Vec<String>,
    seen_frames: Vec<u16>,
    hitbox_on_hit: Option<Rect>,
}

impl Game for AuthoringDemo {
    fn update(&mut self, ctx: &mut Ctx) {
        let sheet = ctx.assets.sheet(self.sheet);
        // Advance deterministically by 50 ms per tick.
        self.anim.tick(sheet, 50.0);
        self.sprite = sheet.sprite(&self.anim);
        self.seen_frames.push(self.anim.frame);
        for ev in self.anim.events(sheet) {
            self.seen_events.push(ev.to_string());
            if ev == "impact" {
                self.hitbox_on_hit = sheet.hitbox(self.anim.frame as usize);
            }
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
        frame.sprite(self.sprite, Vec2::new(16.0, 24.0)).unlit();
        frame.panel(&self.panel, Rect { x: 32, y: 6, w: 20, h: 20 }).unlit();
    }
}

#[test]
fn headless_game_loads_packed_quantized_sheet_with_builder_sidecar_and_plays_tags_and_events() {
    let dir = scratch("headless_game_e2e");
    let pal = Palette::from_hex(&[0x181425, 0xe43b44, 0x3e8948, 0x0095e9, 0xfeae34]);
    let pal_rgbs: Vec<[u8; 3]> = pal.colors.iter().map(|c| c.to_rgb8()).collect();

    // Pack 3 off-palette frames into a horizontal strip and quantize onto `Palette`.
    let f0 = dir.join("f0.png");
    let f1 = dir.join("f1.png");
    let f2 = dir.join("f2.png");
    write_frame_png(&f0, [225, 55, 65], [248, 178, 50]);
    write_frame_png(&f1, [58, 140, 70], [248, 178, 50]);
    write_frame_png(&f2, [10, 145, 238], [225, 55, 65]);

    let packed = pack_png_strip(&[&f0, &f1, &f2], PackOpts::strip()).unwrap();
    let raw_png = dir.join("knight_raw.png");
    let sheet_png = dir.join("knight.png");
    packed.write_png(&raw_png).unwrap();
    quantize_png_palette(&raw_png, &sheet_png, &pal).unwrap();

    SidecarBuilder::from_packed("knight.png", &packed)
        .unwrap()
        .default_duration_ms(100)
        .tag_with("attack", 0, 2, AnimDirection::Forward, 1, Some("swing".into()))
        .pivot(8, 16)
        .slice(SidecarSlice::keyed(
            "hitbox",
            vec![
                SidecarSliceKey::new(0, Rect { x: 2, y: 2, w: 12, h: 12 }),
                SidecarSliceKey::new(1, Rect { x: 4, y: 2, w: 10, h: 10 }),
            ],
        ))
        .nine_slice("box", Rect { x: 2, y: 2, w: 12, h: 12 }, Rect { x: 4, y: 4, w: 4, h: 4 })
        .frame_event(0, "windup")
        .frame_event(1, "impact")
        .frame_event(2, "followthrough")
        .write_for_png(&sheet_png)
        .unwrap();

    let mut cfg = Config::new("sidecar_authoring_e2e");
    cfg.gfx = GfxConfig {
        virtual_size: (64, 36),
        guard: 0,
        max_sprites: 128,
        max_particles: 16,
        ..Default::default()
    };

    let png_for_init = sheet_png.clone();
    let pal_for_init = pal.clone();
    let mut game = HeadlessGame::new(&cfg, 1, move |ctx: &mut Ctx| {
        ctx.hot_reload.enabled = false;
        ctx.gfx.set_palette(Some(pal_for_init.clone()));
        let id = ctx.assets.load_sheet(ctx.gfx, "knight", &png_for_init, Pivot::TopLeft).unwrap();
        let sheet = ctx.assets.sheet(id);
        let anim = sheet.tag("attack");
        let sprite = sheet.sprite(&anim);
        let panel = sheet.panel("box").expect("9-slice panel loaded");
        AuthoringDemo {
            sheet: id,
            anim,
            sprite,
            panel,
            seen_events: Vec::new(),
            seen_frames: Vec::new(),
            hitbox_on_hit: None,
        }
    })
    .unwrap();

    assert_eq!(game.engine.assets.sheet_origin(game.engine.game.sheet), Some(&SheetOrigin::Sidecar { app: SIDECAR_APP.into() }));
    assert!(game.engine.assets.take_errors().is_empty(), "zero asset errors on load");

    // Step 8 ticks (400 ms total across three 100 ms frames -> completes the 1-pass attack tag).
    for _ in 0..8 {
        game.step();
    }
    assert!(game.engine.game.anim.finished(), "1-pass tag finished");
    assert_eq!(game.engine.game.seen_events, vec!["swing", "windup", "impact", "followthrough"]);
    assert_eq!(game.engine.game.hitbox_on_hit, Some(Rect { x: -4, y: -14, w: 10, h: 10 }));

    // Verify rendered Virtual Frame pixels are non-blank and strictly in the palette.
    let (vw, vh, rgba) = game.engine.renderer.read_final();
    assert_eq!((vw, vh), (64, 36));
    let mut non_black = 0usize;
    for px in rgba.chunks_exact(4) {
        if px[0] != 0 || px[1] != 0 || px[2] != 0 {
            non_black += 1;
            assert!(pal_rgbs.contains(&[px[0], px[1], px[2]]), "rendered pixel {px:?} not in palette");
        }
    }
    assert!(non_black > 200, "expected rendered sprite and 9-slice panel pixels, got {non_black}");
    assert!(game.engine.assets.take_errors().is_empty(), "zero asset errors after playback & render");
}

#[test]
fn sidecar_builder_refuses_to_overwrite_external_app_sidecar() {
    let dir = scratch("external_sidecar_guard");
    let png = dir.join("knight.png");
    let sc = sidecar_path(&png);
    write_frame_png(&png, [220, 40, 40], [250, 180, 45]);

    let aseprite_bytes = br#"{ "frames": [{ "frame": { "x": 0, "y": 0, "w": 16, "h": 16 }, "sourceSize": { "w": 16, "h": 16 }, "duration": 100 }], "meta": { "app": "http://www.aseprite.org/", "image": "knight.png", "size": { "w": 16, "h": 16 } } }"#;
    std::fs::write(&sc, aseprite_bytes).unwrap();

    let builder = SidecarBuilder::from_png(&png, voidlith::assets::Grid::new(16, 16))
        .unwrap()
        .tag("idle", 0, 0);

    let err = builder.write_for_png(&png).unwrap_err();
    assert!(err.contains("aseprite"), "expected external-app refusal, got: {err}");
    assert_eq!(std::fs::read(&sc).unwrap(), aseprite_bytes, "external Aseprite sidecar must remain byte-for-byte untouched");

    let err = builder.write(&sc).unwrap_err();
    assert!(err.contains("aseprite"), "expected external-app refusal on write(), got: {err}");
    assert_eq!(std::fs::read(&sc).unwrap(), aseprite_bytes, "external Aseprite sidecar must remain byte-for-byte untouched");
}
