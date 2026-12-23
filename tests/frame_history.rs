//! Demand-gated Frame History capture, `Buf::History` across custom-pass stages,
//! and `BufferView::FrameHistory`.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::gfx::custom::{Buf, CustomPass, Stage};
use std::path::PathBuf;

const W: u32 = 48;
const H: u32 = 32;
const GUARD: u32 = 8;

fn headless() -> Headless {
    let cfg = GfxConfig { virtual_size: (W, H), guard: GUARD, max_sprites: 128, max_particles: 64, ..Default::default() };
    Headless::new(cfg, 2).unwrap()
}

fn solid_sprite(h: &mut Headless, w: u32, h_px: u32, rgb: [u8; 3]) -> Sprite {
    let rgba: Vec<u8> = (0..w * h_px).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    h.renderer.add_sprite(w, h_px, &rgba, None, (0, 0)).unwrap()
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn srgb8(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

fn close(got: [u8; 3], want: [u8; 3], what: &str) {
    let off = got.iter().zip(want).map(|(&g, w)| (g as i32 - w as i32).abs()).max().unwrap();
    assert!(off <= 3, "{what}: got {got:?}, want {want:?}");
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let d = std::env::temp_dir().join(format!("voidlith-fh-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }

    fn write(&self, name: &str, text: &str) -> String {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_str().unwrap().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn before_quantize_history_is_zero_on_frame_1_reads_frame_1_on_frame_2_and_resets_after_gap() {
    let mut h = headless();
    let red = solid_sprite(&mut h, 8, 8, [220, 40, 20]);
    let blue = solid_sprite(&mut h, 8, 8, [20, 60, 220]);

    // Outputs Frame History directly where there is no foreground, or replaces lit with history.
    // To verify frame 1 vs frame 2 cleanly, output: if current pixel is black, show history; else show current.
    let shader = "
fn custom(in: PassIn) -> vec4f {
    let prev = history_at(vec2i(in.scene));
    if (in.color.r + in.color.g + in.color.b < 0.001) {
        return vec4f(prev.rgb, 1.0);
    }
    return in.color;
}
";
    let pass = h.renderer.custom_pass_wgsl("show_history.wgsl", shader, Stage::BeforeQuantize, &[Buf::History]).unwrap();
    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    // Frame 1: red sprite at (8, 8), nothing at (28, 8). History must be vec4f(0.0).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(red, Vec2::new(8.0, 8.0)).layer(1);
        f.pass(pass);
    }
    h.render();
    let img1 = h.renderer.read_final();
    close(px(&img1, 10, 10), [220, 40, 20], "frame 1 draws red sprite");
    assert_eq!(px(&img1, 30, 10), [0, 0, 0], "frame 1 history is zero");

    // Frame 2: blue sprite at (28, 8), nothing at (8, 8). History at (10, 10) reads frame 1's red.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(blue, Vec2::new(28.0, 8.0)).layer(1);
        f.pass(pass);
    }
    h.render();
    let img2 = h.renderer.read_final();
    close(px(&img2, 10, 10), [220, 40, 20], "frame 2 reads frame 1 lit from Frame History");
    close(px(&img2, 30, 10), [20, 60, 220], "frame 2 draws blue sprite");

    // Frame 3: pass NOT requested (demand-gated skip). Frame History capture is skipped.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(red, Vec2::new(8.0, 8.0)).layer(1);
    }
    h.render();
    assert_eq!(
        h.renderer.read_buffer(BufferView::FrameHistory).2.as_chunks::<4>().0.iter().find(|p| p[..3] != [0, 0, 0]),
        None,
        "demand-gated frame without history consumers must report empty FrameHistory inspector"
    );

    // Frame 4: pass requested again after gap; continuity must reset so history_valid == 0 -> black.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.pass(pass);
    }
    h.render();
    let img4 = h.renderer.read_final();
    assert_eq!(px(&img4, 10, 10), [0, 0, 0], "non-consecutive gap resets history_valid to 0");
    assert_eq!(px(&img4, 30, 10), [0, 0, 0], "no stale pixels carried after gap");
}

#[test]
fn earlier_stage_after_opaque_and_screen_stage_can_read_frame_history() {
    let mut h = headless();
    let green = solid_sprite(&mut h, 10, 10, [30, 210, 50]);
    let backdrop = solid_sprite(&mut h, W, H, [10, 10, 10]);

    // Stage::AfterOpaque must accept Buf::History (not rejected by Stage::can_read).
    // Replaces albedo with Frame History where history is non-black.
    let after_opaque_shader = "
fn custom(in: PassIn) -> vec4f {
    let prev = history_at(vec2i(in.scene));
    if (prev.r + prev.g + prev.b > 0.01) {
        return vec4f(prev.rgb, in.color.a);
    }
    return in.color;
}
";
    let early = h.renderer.custom_pass_wgsl("early_history.wgsl", after_opaque_shader, Stage::AfterOpaque, &[Buf::History]).unwrap();

    // Stage::Screen must also accept Buf::History and read previous frame's lit via in.scene.
    let screen_shader = "
fn custom(in: PassIn) -> vec4f {
    let prev = history_at(vec2i(floor(in.scene)));
    return vec4f(max(in.color.rgb, prev.rgb), 1.0);
}
";
    let screen = h.renderer.custom_pass_wgsl("screen_history.wgsl", screen_shader, Stage::Screen, &[Buf::History]).unwrap();

    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    // Frame 1: draw green sprite at (6, 6) with early pass active.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(green, Vec2::new(6.0, 6.0)).layer(1);
        f.pass(early);
    }
    h.render();
    close(px(&h.renderer.read_final(), 10, 10), [30, 210, 50], "frame 1 green sprite");

    // Frame 2: draw dark backdrop (so material.a == 1); Stage::AfterOpaque reads previous frame's lit into albedo.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(backdrop, Vec2::ZERO).layer(0);
        f.pass(early);
    }
    h.render();
    close(px(&h.renderer.read_buffer(BufferView::Albedo), 10, 10), [30, 210, 50], "Stage::AfterOpaque wrote previous frame lit to albedo");
    close(px(&h.renderer.read_final(), 10, 10), [30, 210, 50], "Stage::AfterOpaque reads previous frame lit");

    // Frame 3: draw nothing; Stage::Screen reads previous frame's lit into the window output (2x scale).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.pass(screen);
    }
    h.render();
    let out = h.read_output();
    close(px(&out, 20, 20), [30, 210, 50], "Stage::Screen reads previous frame lit");
}

#[test]
fn camera_scroll_locks_history_at_to_world_and_history_raw_at_to_screen() {
    let mut h = headless();
    let marker = solid_sprite(&mut h, 4, 4, [240, 200, 40]);

    let world_locked = h
        .renderer
        .custom_pass_wgsl(
            "world_locked.wgsl",
            "fn custom(in: PassIn) -> vec4f { return vec4f(max(in.color.rgb, history_at(vec2i(in.scene)).rgb), 1.0); }",
            Stage::BeforeQuantize,
            &[Buf::History],
        )
        .unwrap();
    let screen_locked = h
        .renderer
        .custom_pass_wgsl(
            "screen_locked.wgsl",
            "fn custom(in: PassIn) -> vec4f { return vec4f(max(in.color.rgb, history_raw_at(vec2i(in.scene)).rgb), 1.0); }",
            Stage::BeforeQuantize,
            &[Buf::History],
        )
        .unwrap();

    // Part A: world-locked history_at(scene)
    let cam1 = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);
    let cam2 = cam1 + Vec2::new(6.0, 3.0);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam1);
        f.sprite(marker, Vec2::new(20.0, 14.0)).layer(1);
        f.pass(world_locked);
    }
    h.render();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam2);
        f.pass(world_locked);
    }
    h.render();
    let img_world = h.renderer.read_final();
    // World pixel (21, 15) moved on screen from (21, 15) to (15, 12) when camera moved (+6, +3).
    close(px(&img_world, 15, 12), [240, 200, 40], "history_at stays world-locked after camera scroll");
    assert_eq!(px(&img_world, 21, 15), [0, 0, 0], "old screen location is empty under world-locked history_at");

    // Part B: screen-locked history_raw_at(scene) (after a 1-frame gap to start clean)
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam1);
    }
    h.render();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam1);
        f.sprite(marker, Vec2::new(20.0, 14.0)).layer(1);
        f.pass(screen_locked);
    }
    h.render();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam2);
        f.pass(screen_locked);
    }
    h.render();
    let img_raw = h.renderer.read_final();
    // Screen-locked history_raw_at reads the same screen pixel (21, 15) regardless of camera scroll.
    close(px(&img_raw, 21, 15), [240, 200, 40], "history_raw_at stays screen-locked after camera scroll");
    assert_eq!(px(&img_raw, 15, 12), [0, 0, 0], "world-shifted pixel is empty under screen-locked history_raw_at");
}

#[test]
fn camera_teleport_past_internal_bounds_resets_history_valid() {
    let mut h = headless();
    let white = solid_sprite(&mut h, 12, 12, [255, 255, 255]);

    // Write green if pass_info.history_valid > 0.5, else copy current color + history_raw_at.
    let shader = "
fn custom(in: PassIn) -> vec4f {
    let prev = history_raw_at(vec2i(in.scene));
    if (pass_info.history_valid > 0.5) {
        return vec4f(in.color.r, max(in.color.g, 1.0), prev.b, 1.0);
    }
    return vec4f(in.color.rgb + prev.rgb, 1.0);
}
";
    let pass = h.renderer.custom_pass_wgsl("teleport_check.wgsl", shader, Stage::BeforeQuantize, &[Buf::History]).unwrap();
    let (iw, _ih) = h.renderer.internal_size();
    let cam1 = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    // Frame 1: draw white sprite at (16, 10).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam1);
        f.sprite(white, Vec2::new(16.0, 10.0)).layer(1);
        f.pass(pass);
    }
    h.render();

    // Frame 2: teleport camera by +iw (past internal width). history_valid must be 0 -> black everywhere.
    let cam2 = cam1 + Vec2::new(iw as f32 + 10.0, 0.0);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam2);
        f.pass(pass);
    }
    h.render();
    let img2 = h.renderer.read_final();
    assert_eq!(px(&img2, 20, 14), [0, 0, 0], "teleport beyond internal bounds must clear history_valid and return zero");

    // Frame 3: stay at cam2; now consecutive with Frame 2 so history_valid == 1 (green channel lights up).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam2);
        f.pass(pass);
    }
    h.render();
    let img3 = h.renderer.read_final();
    assert_eq!(px(&img3, 20, 14), [0, 255, 0], "consecutive frame after teleport restores history_valid");
}

#[test]
fn recursive_feedback_in_before_quantize_carries_across_three_frames() {
    let mut h = headless();
    let white = solid_sprite(&mut h, 8, 8, [255, 255, 255]);

    // Recursive decay: current + 0.5 * previous Frame History.
    let shader = "
fn custom(in: PassIn) -> vec4f {
    let prev = history_at(vec2i(in.scene));
    return vec4f(in.color.rgb + prev.rgb * 0.5, 1.0);
}
";
    let pass = h.renderer.custom_pass_wgsl("recursive_decay.wgsl", shader, Stage::BeforeQuantize, &[Buf::History]).unwrap();
    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    // Frame 1: white sprite -> linear 1.0 -> sRGB 255.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(white, Vec2::new(16.0, 12.0)).layer(1);
        f.pass(pass);
    }
    h.render();
    close(px(&h.renderer.read_final(), 20, 16), [255, 255, 255], "frame 1 white");

    // Frame 2: no sprite -> 0.5 * 1.0 = 0.5 linear.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.pass(pass);
    }
    h.render();
    let w2 = srgb8(0.5);
    close(px(&h.renderer.read_final(), 20, 16), [w2, w2, w2], "frame 2 carries half of frame 1");

    // Frame 3: no sprite -> 0.5 * 0.5 = 0.25 linear (proves capture happens after BeforeQuantize).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.pass(pass);
    }
    h.render();
    let w3 = srgb8(0.25);
    close(px(&h.renderer.read_final(), 20, 16), [w3, w3, w3], "frame 3 carries quarter of frame 1 recursively");
}

#[test]
fn buffer_view_frame_history_shows_captured_lit_without_affecting_sprite_trail_history() {
    let mut h = headless();
    h.renderer.settings.trail_ticks = 10.0;
    let plain = solid_sprite(&mut h, 6, 6, [40, 200, 240]);
    let trail_spr = solid_sprite(&mut h, 6, 6, [240, 50, 40]);
    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    // Frame 1: buffer_view Off, no Buf::History pass -> FrameHistory is demand-gated off,
    // while sprite `.trail(1.0)` writes BufferView::History normally.
    h.renderer.sim_steps = 1;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(plain, Vec2::new(6.0, 10.0)).layer(1);
        f.sprite(trail_spr, Vec2::new(26.0, 10.0)).layer(1).trail(1.0);
    }
    h.render();
    let sprite_hist = h.renderer.read_buffer(BufferView::History);
    assert!(px(&sprite_hist, 29, 13)[0] > 150, "BufferView::History holds sprite trail: {:?}", px(&sprite_hist, 29, 13));
    assert_eq!(px(&sprite_hist, 9, 13), [0, 0, 0], "BufferView::History excludes non-trail sprite");
    assert_eq!(px(&h.renderer.read_buffer(BufferView::FrameHistory), 9, 13), [0, 0, 0], "FrameHistory is black when unused");

    // Frame 2: switch settings.buffer_view = BufferView::FrameHistory -> triggers capture and displays it.
    // Move trail sprite away so its old position only exists in the sprite trail buffer.
    h.renderer.settings.buffer_view = BufferView::FrameHistory;
    h.renderer.sim_steps = 1;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(plain, Vec2::new(6.0, 10.0)).layer(1);
        f.sprite(trail_spr, Vec2::new(36.0, 10.0)).layer(1).trail(1.0);
    }
    h.render();
    let live_fh = h.renderer.read_final();
    let read_fh = h.renderer.read_buffer(BufferView::FrameHistory);
    assert_eq!(live_fh.2, read_fh.2, "live BufferView::FrameHistory matches read_buffer(BufferView::FrameHistory)");
    // Captured HDR lit includes the non-trail cyan sprite (soft_clip is identity for SDR <= 1.0).
    close(px(&read_fh, 9, 13), [40, 200, 240], "BufferView::FrameHistory shows captured full-frame lit");

    // Sprite trail BufferView::History is completely unaffected and still holds the faded red trail at (29, 13).
    let sprite_hist2 = h.renderer.read_buffer(BufferView::History);
    assert!(px(&sprite_hist2, 29, 13)[0] > 100, "sprite trail BufferView::History remains intact: {:?}", px(&sprite_hist2, 29, 13));
    assert_eq!(px(&sprite_hist2, 9, 13), [0, 0, 0], "sprite trail BufferView::History still excludes non-trail sprite");
}

#[test]
fn custom_pass_reading_buf_history_hot_reloads_cleanly() {
    let dir = TempDir::new("reload");
    let v1 = "
fn custom(in: PassIn) -> vec4f {
    let prev = history_at(vec2i(in.scene));
    return vec4f(max(in.color.r, prev.r), in.color.g, in.color.b, 1.0);
}
";
    let v2 = "
// reloaded version: copies previous red channel into blue too
fn custom(in: PassIn) -> vec4f {
    let prev = history_at(vec2i(in.scene));
    return vec4f(max(in.color.r, prev.r), in.color.g, max(in.color.b, prev.r), 1.0);
}
";
    let path = dir.write("hist_reload.wgsl", v1);
    let mut h = headless();
    let red = solid_sprite(&mut h, 8, 8, [255, 0, 0]);
    let pass = h.renderer.custom_pass(CustomPass { shader: &path, stage: Stage::BeforeQuantize, reads: &[Buf::History] }).unwrap();
    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    // Frame 1: draw red sprite.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(red, Vec2::new(16.0, 12.0)).layer(1);
        f.pass(pass);
    }
    h.render();

    // Frame 2 (v1): red carried in red only.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.pass(pass);
    }
    h.render();
    close(px(&h.renderer.read_final(), 20, 16), [255, 0, 0], "v1 carries red channel only");

    // Edit shader on disk and hot-reload.
    dir.write("hist_reload.wgsl", v2);
    let reload = h.renderer.reload_shaders();
    assert!(reload.errors.is_empty(), "reload errors: {:?}", reload.errors);
    assert_eq!(reload.reloaded.len(), 1, "reloaded: {:?}", reload.reloaded);

    // Frame 3 (v2): previous frame's red is now copied into red AND blue (magenta).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.pass(pass);
    }
    h.render();
    close(px(&h.renderer.read_final(), 20, 16), [255, 0, 255], "v2 after hot-reload reads Buf::History cleanly");

    // Broken edit keeps v2 pipeline alive.
    dir.write("hist_reload.wgsl", "fn custom(in: PassIn) -> vec4f { return history_at(in.scene); }\n");
    let broken = h.renderer.reload_shaders();
    assert!(broken.reloaded.is_empty());
    assert_eq!(broken.errors.len(), 1, "type mismatch error expected");

    // Frame 4: old v2 pipeline still works and reads Frame History.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.pass(pass);
    }
    h.render();
    close(px(&h.renderer.read_final(), 20, 16), [255, 0, 255], "broken reload preserves working Buf::History pass");
}
