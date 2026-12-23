//! `Camera::follow` (SPEC.md sections 7.2 and 7.4): a camera that follows a
//! target tracks its snapped position, so the target's sprite stays still on screen.

use voidlith::prelude::*;

const VIEW: Vec2 = Vec2::new(320.0, 180.0);

/// Where a sprite at `pos` lands on screen, in virtual pixels, with the view centred on
/// `center`: it is drawn on the pixel `floor(pos + 0.5)` (SPEC 7.2) and the picture is
/// scrolled by the camera's whole top-left, then by its fraction in the upscale (SPEC 7.1).
fn on_screen(pos: Vec2, center: Vec2) -> Vec2 {
    (pos + 0.5).floor() - (center - VIEW * 0.5)
}

/// A target that wanders at sub-pixel speeds: each axis changes speed every 50 ticks.
fn speed(tick: u32) -> Vec2 {
    const SPEEDS: [f32; 6] = [0.13, 0.37, -0.21, 0.71, 0.05, -0.49];
    let k = (tick / 50) as usize;
    Vec2::new(SPEEDS[k % 6], SPEEDS[(k + 3) % 6] * 0.6)
}

/// Runs a target for 600 ticks under `cam` and returns, for every tick after `settle`,
/// the sprite's screen position at the tick and at three moments between ticks.
fn screen_track(mut cam: Camera, start: Vec2, settle: u32) -> Vec<Vec2> {
    let mut pos = start;
    let mut out = Vec::new();
    for tick in 0..600 {
        let prev = pos;
        pos += speed(tick);
        cam.follow(pos, None);
        if tick >= settle {
            out.push(on_screen(pos, cam.center()));
            for alpha in [0.25, 0.5, 0.75] {
                let drawn = prev.lerp(pos, alpha);
                out.push(on_screen(drawn, cam.at(alpha)));
            }
        }
    }
    out
}

fn assert_still(track: &[Vec2], what: &str) {
    let first = track[0];
    let worst = track.iter().map(|p| (*p - first).abs().max_element()).fold(0.0, f32::max);
    assert!(worst < 1e-3, "{what}: the followed sprite moved {worst} pixels against the camera once it had caught up");
}

#[test]
fn a_followed_sprite_never_moves_against_the_camera() {
    // The camera starts 60 pixels off and eases in; after that the sprite is still on screen.
    let cam = Camera::new(VIEW, Vec2::new(1000.0, 500.0)).pixel_snap(true);
    assert_still(&screen_track(cam, Vec2::new(1060.3, 540.7), 120), "no dead zone");
}

#[test]
fn a_followed_sprite_pushing_the_dead_zone_never_moves_against_the_camera() {
    // The target walks right out of a 24 by 12 box, then pushes the box's right edge at two
    // sub-pixel speeds. On every tick the camera moves, the sprite is at the same place on
    // screen, at the tick and halfway to the next.
    let mut cam = Camera::new(VIEW, Vec2::new(0.0, 0.0)).pixel_snap(true).dead_zone(Vec2::new(12.0, 6.0));
    let mut pos = Vec2::new(0.3, 0.6);
    let mut last: Option<(Vec2, Vec2)> = None;
    for tick in 0..600 {
        let prev = pos;
        pos.x += 0.17 + 0.2 * ((tick / 100) % 2) as f32;
        cam.follow(pos, None);
        if tick < 120 || cam.center().x == cam.prev().x {
            continue;
        }
        let here = on_screen(pos, cam.center());
        let between = on_screen(prev.lerp(pos, 0.5), cam.at(0.5));
        if let Some((a, b)) = last {
            assert!((here.x - a.x).abs() < 1e-3 && (between.x - b.x).abs() < 1e-3, "tick {tick}: the sprite at the dead zone's edge moved on screen, {a} to {here}");
        }
        last = Some((here, between));
    }
    let (here, _) = last.expect("the camera never moved");
    assert!((here.x - (VIEW.x * 0.5 + 12.0)).abs() < 1e-3, "the sprite pushes the camera from the dead zone's right edge, not from {here}");
}

#[test]
fn a_camera_eased_toward_the_raw_position_would_jitter() {
    // The check above can fail: a camera that eases toward the unsnapped target, as games
    // wrote it by hand, moves the sprite on screen by most of a pixel at sub-pixel speeds.
    let (mut cam, mut pos) = (Vec2::new(1060.0, 540.0), Vec2::new(1060.3, 540.7));
    let mut track = Vec::new();
    for tick in 0..600 {
        pos += speed(tick);
        cam += (pos - cam) * 0.1;
        if tick >= 120 {
            track.push(on_screen(pos, cam));
        }
    }
    let worst = track.iter().map(|p| (*p - track[0]).abs().max_element()).fold(0.0, f32::max);
    assert!(worst > 0.5, "the hand-written camera moved the sprite only {worst} pixels");
}

#[test]
fn the_camera_leans_toward_the_look_point_and_settles() {
    let mut cam = Camera::new(VIEW, Vec2::ZERO).lead(0.2, 32.0);
    cam.cut(Vec2::ZERO, None);
    for _ in 0..30 {
        cam.follow(Vec2::ZERO, Some(Vec2::new(100.0, 0.0)));
    }
    assert!((cam.center().x - 20.0).abs() < 1.0 && cam.center().x < 20.0, "after half a second the lean is most of the way: {}", cam.center());
    for _ in 0..200 {
        cam.follow(Vec2::ZERO, Some(Vec2::new(1000.0, 0.0)));
    }
    assert_eq!(cam.center(), Vec2::new(32.0, 0.0), "the lean settles exactly at its longest");
}

#[test]
fn the_view_stays_inside_the_bounds() {
    let mut cam = Camera::new(VIEW, Vec2::new(400.0, 300.0)).bounds(Vec2::ZERO, Vec2::new(960.0, 544.0));
    cam.cut(Vec2::new(5.0, 5.0), None);
    assert_eq!(cam.view_rect().0, Vec2::ZERO, "at the top-left corner the view is pushed in");
    cam.cut(Vec2::new(2000.0, 2000.0), None);
    assert_eq!(cam.view_rect().1, Vec2::new(960.0, 544.0), "past the bottom-right corner too");
    // A world narrower than the view is centred in it.
    let mut narrow = Camera::new(VIEW, Vec2::ZERO).bounds(Vec2::ZERO, Vec2::new(200.0, 100.0));
    narrow.cut(Vec2::new(10.0, 90.0), None);
    assert_eq!(narrow.center(), Vec2::new(100.0, 50.0));
    // While the view is held at an edge it does not move, between ticks either.
    let mut pos = Vec2::new(30.0, 30.0);
    cam.cut(pos, None);
    for _ in 0..20 {
        pos += Vec2::new(-0.3, 0.0);
        cam.follow(pos, None);
        assert_eq!(cam.at(0.5), cam.center());
        assert_eq!(cam.center().x, VIEW.x * 0.5);
    }
}

#[test]
fn a_target_that_jumps_is_eased_to() {
    let mut cam = Camera::new(VIEW, Vec2::ZERO);
    cam.cut(Vec2::ZERO, None);
    cam.follow(Vec2::new(200.0, 0.0), None);
    let first = cam.center().x;
    assert!(first > 0.0 && first < 40.0, "a teleport is not cut to: the camera moved {first}");
    assert_eq!(cam.at(0.5), Vec2::new(first * 0.5, 0.0), "the tick of the jump is blended");
    for _ in 0..120 {
        cam.follow(Vec2::new(200.0, 0.0), None);
    }
    assert_eq!(cam.center(), Vec2::new(200.0, 0.0), "and it gets there");
    // A cut goes at once, with no blend.
    cam.cut(Vec2::new(-50.0, 7.0), None);
    assert_eq!((cam.center(), cam.at(0.5)), (Vec2::new(-50.0, 7.0), Vec2::new(-50.0, 7.0)));
}

#[test]
fn default_camera_tracks_sub_pixel_positions_and_zooms_smoothly() {
    let mut cam = Camera::new(Vec2::new(1920.0, 1080.0), Vec2::ZERO).bounds(Vec2::ZERO, Vec2::new(3840.0, 2160.0));
    assert!(!cam.pixel_snap);
    assert_eq!(cam.zoom, 1.0);
    cam.cut(Vec2::new(1200.25, 700.75), None);
    assert_eq!(cam.center(), Vec2::new(1200.25, 700.75));
    cam.follow(Vec2::new(1200.62, 700.75), None);
    assert!((cam.center().x - 1200.62).abs() < 1e-4);
    assert!((cam.at(0.5).x - 1200.435).abs() < 1e-4);

    // Zoom changes effective view and bounds clamping.
    cam.set_zoom(2.0);
    assert!((cam.zoom_at(0.0) - 1.0).abs() < 1e-5);
    assert!((cam.zoom_at(0.5) - 1.5).abs() < 1e-5);
    assert!((cam.zoom_at(1.0) - 2.0).abs() < 1e-5);
    assert_eq!(cam.effective_view(), Vec2::new(960.0, 540.0));
    cam.cut(Vec2::new(100.0, 100.0), None);
    assert_eq!(cam.center(), Vec2::new(480.0, 270.0));
    assert_eq!(cam.view_rect(), (Vec2::ZERO, Vec2::new(960.0, 540.0)));
    assert_eq!(cam.zoom_at(0.5), 2.0);

    // Eased zoom approaches target smoothly.
    cam.zoom_toward(0.5, 0.25);
    assert!((cam.zoom - 1.625).abs() < 1e-5);
    assert!((cam.zoom_at(0.5) - 1.8125).abs() < 1e-5);
}
