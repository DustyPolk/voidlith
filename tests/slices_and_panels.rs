//! Slices and nine-slice panels from Aseprite files (SPEC.md sections 8.4 and 17.1). They need a GPU adapter (a software one is fine).
//!
//! `tests/assets/slices.aseprite` is a 32 x 24 canvas of four frames, all alike:
//! - a 12 x 12 panel at the top left whose pixel (x, y) is (40 + 16x, 40 + 16y, 20 + 25p),
//!   p being which of the nine 4 x 4 pieces it is in (0 to 8, row by row), so every pixel
//!   is its own colour;
//! - a grey figure at x 16..25, y 2..19;
//! - three slices: `hitbox` at (16, 2) 4 x 4, keyed again at frame 3 to (20, 6); `hitbox` at
//!   (16, 14) 6 x 3 with the user data `weak`; `box` over the panel with its nine-slice
//!   middle at (4, 4) 4 x 4.
//!
//! `slices_changed.aseprite` is the same with the panel's top-left corner white and the
//! middle of `box` at (2, 2) 8 x 8. `assets/slices_key.py` says how both were made.

use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::assets::{Assets, Rect, Slice, load_aseprite};
use std::path::Path;

const ART: &str = "tests/assets/slices.aseprite";
const CHANGED: &str = "tests/assets/slices_changed.aseprite";
const OUT: &str = "target/shots/74c";

type Image = (u32, u32, Vec<u8>);

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (96, 54), guard: 8, max_sprites: 512, max_particles: 64, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

/// Renders one frame whose view covers world (0, 0)..(96, 54), and returns the scene.
fn shot(h: &mut Headless, draw: impl FnOnce(&mut Frame)) -> Image {
    render(h, draw);
    h.renderer.read_final()
}

/// The same, but returns what reaches the screen: the scene with the overlay over it.
fn ui_shot(h: &mut Headless, draw: impl FnOnce(&mut Frame)) -> Image {
    render(h, draw);
    h.read_output()
}

fn render(h: &mut Headless, draw: impl FnOnce(&mut Frame)) {
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 27.0));
        draw(&mut f);
    }
    h.render();
}

fn px(img: &Image, x: i32, y: i32) -> [u8; 3] {
    let i = ((y as u32 * img.0 + x as u32) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn save(name: &str, img: &Image) {
    std::fs::create_dir_all(OUT).unwrap();
    save_png(format!("{OUT}/{name}.png"), img.0, img.1, &img.2).unwrap();
}

/// The colour of the art's panel pixel (x, y).
fn art(x: u32, y: u32) -> [u8; 3] {
    let piece = x / 4 + 3 * (y / 4);
    [(40 + x * 16) as u8, (40 + y * 16) as u8, (20 + piece * 25) as u8]
}

/// Which pixel of the art a pixel of a panel `len` long shows, along one axis of a panel cut
/// `near`, `middle`, `far`: the near and far pieces as they are, the middle repeated.
fn source(at: u32, len: u32, [near, middle, far]: [u32; 3]) -> u32 {
    if at < near {
        at
    } else if at >= len - far {
        near + middle + (at - (len - far))
    } else {
        near + (at - near) % middle
    }
}

/// Checks every pixel of a panel drawn at `rect` against `want`, the colour expected for each
/// pixel of the art, and the ring of pixels round it, which must be the clear background.
fn check_panel(img: &Image, rect: Rect, cut: ([u32; 3], [u32; 3]), want: impl Fn(u32, u32) -> [u8; 3]) {
    for y in -1..=rect.h {
        for x in -1..=rect.w {
            let got = px(img, rect.x + x, rect.y + y);
            if x < 0 || y < 0 || x == rect.w || y == rect.h {
                assert_eq!(got, [0, 0, 0], "pixel {x},{y} is outside the {}x{} panel", rect.w, rect.h);
                continue;
            }
            let (sx, sy) = (source(x as u32, rect.w as u32, cut.0), source(y as u32, rect.h as u32, cut.1));
            assert_eq!(got, want(sx, sy), "pixel {x},{y} of the {}x{} panel should show the art's {sx},{sy}", rect.w, rect.h);
        }
    }
}

#[test]
fn every_slice_is_read_with_its_keys_and_user_data() {
    let mut h = renderer();
    let sheet = load_aseprite(&mut h.renderer, ART, Pivot::TopLeft).unwrap();
    assert_eq!(sheet.frames.len(), 4);
    assert_eq!(sheet.slices.len(), 3);

    let hitboxes: Vec<&Slice> = sheet.slices_named("HitBox").collect();
    assert_eq!(hitboxes.len(), 2, "both slices named hitbox are read");
    let moving = hitboxes.iter().find(|s| s.data.is_none()).unwrap();
    let weak = hitboxes.iter().find(|s| s.data.as_deref() == Some("weak")).unwrap();
    for f in 0..3 {
        assert_eq!(moving.on(f).unwrap().rect, Rect { x: 16, y: 2, w: 4, h: 4 }, "frame {f}");
    }
    assert_eq!(moving.on(3).unwrap().rect, Rect { x: 20, y: 6, w: 4, h: 4 }, "the hitbox moves on frame 3");
    assert_eq!(moving.on(4), None, "there is no frame 4");
    for f in 0..4 {
        assert_eq!(weak.on(f).unwrap().rect, Rect { x: 16, y: 14, w: 6, h: 3 }, "frame {f}");
    }
    // `hitbox` is the first of them on the frame, in the file's order.
    assert!([moving.on(3).unwrap().rect, weak.on(3).unwrap().rect].contains(&sheet.hitbox(3).unwrap()));
    assert_eq!(sheet.hurtbox(0), None);

    let b = sheet.slices_named("box").next().unwrap().on(0).unwrap();
    assert_eq!(b.center, Some(Rect { x: 4, y: 4, w: 4, h: 4 }));
    assert_eq!(b.pivot, None);

    // Slices are relative to the pivot, as the boxes always were.
    let pivoted = load_aseprite(&mut h.renderer, ART, Pivot::At(16, 20)).unwrap();
    let moved = pivoted.slices_named("hitbox").find(|s| s.data.is_none()).unwrap();
    assert_eq!(moved.on(3).unwrap().rect, Rect { x: 4, y: -14, w: 4, h: 4 });
}

#[test]
fn a_panel_keeps_its_corners_at_every_size() {
    let mut h = renderer();
    let sheet = load_aseprite(&mut h.renderer, ART, Pivot::TopLeft).unwrap();
    let panel = sheet.panel("box").expect("the box slice has nine-slice data");
    assert_eq!((panel.columns, panel.rows), ([4, 4, 4], [4, 4, 4]));
    assert_eq!(sheet.panel("hitbox"), None, "a slice without nine-slice data makes no panel");
    assert_eq!(panel.min_size(), (8, 8));
    assert_eq!(panel.fit(3, 30), (8, 30), "never smaller than its corners");
    let cut = ([4, 4, 4], [4, 4, 4]);

    // Its own size, an odd size whose last repeats are cut short both ways, and its corners alone.
    let rects = [Rect { x: 2, y: 2, w: 12, h: 12 }, Rect { x: 18, y: 2, w: 21, h: 14 }, Rect { x: 43, y: 2, w: 8, h: 8 }, Rect { x: 2, y: 20, w: 45, h: 30 }];
    let world = shot(&mut h, |f| {
        for r in rects {
            f.panel(&panel, r).unlit();
        }
    });
    save("world", &world);
    for r in rects {
        check_panel(&world, r, cut, art);
    }

    // On the overlay, the same, and settings reach every piece, the cut ones too.
    let ui = ui_shot(&mut h, |f| {
        for r in rects {
            let drawn = f.ui_panel(&panel, r).tint(Color::linear(1.0, 0.0, 0.0));
            assert!(!drawn.is_empty());
        }
    });
    save("overlay_tinted", &ui);
    for r in rects {
        check_panel(&ui, r, cut, |x, y| [art(x, y)[0], 0, 0]);
    }
    let ui = ui_shot(&mut h, |f| {
        f.ui_panel(&panel, rects[1]);
    });
    check_panel(&ui, rects[1], cut, art);
}

#[test]
fn crop_shows_the_top_left_part_of_a_sprite() {
    let mut h = renderer();
    let sheet = load_aseprite(&mut h.renderer, ART, Pivot::TopLeft).unwrap();
    let corner = sheet.panel("box").unwrap().pieces[0];
    let img = shot(&mut h, |f| {
        f.sprite(corner, Vec2::new(10.0, 10.0)).unlit().crop(3, 2);
        f.sprite(corner, Vec2::new(20.0, 10.0)).unlit().crop(0, 1).flip_x(true);
    });
    for y in 0..5 {
        for x in 0..5 {
            let want = if x < 3 && y < 2 { art(x as u32, y as u32) } else { [0, 0, 0] };
            assert_eq!(px(&img, 10 + x, 10 + y), want, "cropped pixel {x},{y}");
            // Cropped to its top row, then mirrored about its pivot, its top-left: that row,
            // right to left, on the pivot's left.
            let want = if x < 4 && y < 1 { art(3 - x as u32, 0) } else { [0, 0, 0] };
            assert_eq!(px(&img, 16 + x, 10 + y), want, "cropped, flipped pixel {x},{y}");
        }
    }
}

/// Makes sure a file just written counts as changed even when the clock did not move.
fn touch(path: &Path, seconds_ahead: u64) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds_ahead);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

#[test]
fn a_saved_panel_changes_while_the_game_runs() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("slices_and_panels");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ui.aseprite");
    std::fs::copy(ART, &path).unwrap();

    let mut h = renderer();
    let mut assets = Assets::default();
    let id = assets.load_sheet(&mut h.renderer, "ui", &path, Pivot::TopLeft).unwrap();
    let rect = Rect { x: 4, y: 4, w: 30, h: 20 };
    let draw = |h: &mut Headless, assets: &Assets| {
        let panel = assets.sheet(id).panel("box").unwrap();
        ui_shot(h, |f| {
            f.ui_panel(&panel, rect);
        })
    };
    let before = draw(&mut h, &assets);
    check_panel(&before, rect, ([4, 4, 4], [4, 4, 4]), art);
    let pieces = assets.sheet(id).panel("box").unwrap().pieces;

    std::fs::copy(CHANGED, &path).unwrap();
    touch(&path, 2);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1, "{:?}", assets.take_errors());
    let sheet = assets.sheet(id);
    let panel = sheet.panel("box").unwrap();
    assert_eq!((panel.columns, panel.rows), ([2, 8, 2], [2, 8, 2]), "the new nine-slice middle");
    assert_eq!(panel.pieces, pieces, "the pieces keep their sprite ids");
    let moving = sheet.slices_named("hitbox").find(|s| s.data.is_none()).unwrap();
    assert_eq!(moving.on(3).unwrap().rect, Rect { x: 20, y: 6, w: 4, h: 4 }, "the key Aseprite kept");

    let after = draw(&mut h, &assets);
    save("reloaded", &after);
    // The corner pieces are now 2 x 2, and white where the art was painted over.
    check_panel(&after, rect, ([2, 8, 2], [2, 8, 2]), |x, y| if x < 4 && y < 4 { [255; 3] } else { art(x, y) });
}
