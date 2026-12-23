//! Custom passes (SPEC.md section 10.2): full-screen passes written in
//! WGSL, run at one of five stages, reading the scene buffers they name, refused with a
//! message when they do not compile.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::custom::{Buf, CustomPass, Stage};

const W: u32 = 48;
const H: u32 = 24;
const GUARD: u32 = 8;
const GREY: u32 = 0x808080;

fn scene() -> (Headless, Sprite) {
    let cfg = GfxConfig { virtual_size: (W, H), guard: GUARD, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 2).unwrap();
    // A ground that covers the whole internal image, guard band and all.
    let (gw, gh) = (W + 2 * GUARD, H + 2 * GUARD);
    let px = [(GREY >> 16) as u8, (GREY >> 8) as u8, GREY as u8, 255];
    let rgba: Vec<u8> = (0..gw * gh).flat_map(|_| px).collect();
    let ground = h.renderer.add_sprite(gw, gh, &rgba, None, (0, 0)).unwrap();
    (h, ground)
}

fn begin(h: &mut Headless, ground: Sprite) -> Frame<'_> {
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    f.sprite(ground, Vec2::splat(-(GUARD as f32))).layer(1);
    f
}

fn at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn linear(byte: u32) -> f32 {
    let c = byte as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn srgb8(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

fn close(got: [u8; 3], want: [u8; 3], what: &str) {
    let off = got.iter().zip(want).map(|(&g, w)| (g as i32 - w as i32).abs()).max().unwrap();
    assert!(off <= 2, "{what}: got {got:?}, want {want:?}");
}

const TINT: &str = "
struct Params { tint: vec4f };

fn custom(in: PassIn) -> vec4f {
    return vec4f(in.color.rgb * params.tint.rgb, in.color.a);
}
";

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct Tint([f32; 4]);

#[test]
fn a_pass_before_the_quantizer_tints_the_lit_picture_by_its_uniform() {
    let (mut h, ground) = scene();
    let tint = h.renderer.custom_pass_wgsl("tint.wgsl", TINT, Stage::BeforeQuantize, &[Buf::Lit]).unwrap();
    let centre = |h: &Headless| at(&h.renderer.read_final(), W / 2, H / 2);

    begin(&mut h, ground);
    h.render();
    close(centre(&h), [128; 3], "no pass asked for");

    let mut f = begin(&mut h, ground);
    f.pass(tint).uniform(Tint([1.0, 0.5, 0.25, 1.0]));
    h.render();
    let g = linear(128);
    let want = [srgb8(g), srgb8(g * 0.5), srgb8(g * 0.25)];
    close(centre(&h), want, "tinted by the uniform");
    close(at(&h.read_output(), W, H), want, "and so in the window");
    std::fs::create_dir_all("target/shots/72c").unwrap();
    h.save_output("target/shots/72c/tint.png").unwrap();

    let mut f = begin(&mut h, ground);
    f.pass(tint);
    h.render();
    close(centre(&h), want, "a frame that gives no uniform keeps the last one");

    let mut f = begin(&mut h, ground);
    f.pass(tint).uniform(Tint([0.25, 1.0, 1.0, 1.0]));
    h.render();
    close(centre(&h), [srgb8(g * 0.25), 128, 128], "a new uniform");

    begin(&mut h, ground);
    h.render();
    close(centre(&h), [128; 3], "a pass not asked for does not run");
}

/// Each pass checks that the stage before it has run, through the buffers it reads, and
/// leaves a mark the next one checks. A pass that ran out of order would find nothing and
/// write black.
#[test]
fn passes_at_every_stage_run_in_the_pass_order() {
    let (mut h, ground) = scene();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::WHITE;
    let opaque = "fn custom(in: PassIn) -> vec4f { return vec4f(0.5, 0.5, 0.5, in.color.a); }";
    let lighting = "
fn custom(in: PassIn) -> vec4f {
    // The albedo the opaque pass left.
    if (abs(albedo_at(in.scene).r - 0.5) < 0.02) { return vec4f(1.0, 0.0, 1.0, 1.0); }
    return vec4f(0.0, 1.0, 0.0, 1.0);
}";
    let before = "
fn custom(in: PassIn) -> vec4f {
    // The composite: albedo times that light.
    let c = in.color;
    if (c.g < 0.02 && abs(c.b - c.r) < 0.02 && abs(c.r - 0.5) < 0.02) { return vec4f(c.r, 0.25, 0.0, 1.0); }
    return vec4f(0.0, 0.0, 0.0, 1.0);
}";
    let after = "
fn custom(in: PassIn) -> vec4f {
    // The quantizer has written the picture the pass before it left in `lit`.
    if (abs(lit_at(in.scene).g - 0.25) < 0.01 && abs(in.color.g - 0.25) < 0.01) { return vec4f(in.color.r, in.color.g, 0.75, 1.0); }
    return vec4f(0.0, 0.0, 0.0, 1.0);
}";
    let screen = "
fn custom(in: PassIn) -> vec4f {
    // The upscaled picture, and the same pixel of `final` through `in.scene`.
    if (distance(final_at(in.scene).rgb, in.color.rgb) < 0.02 && in.color.b > 0.7) { return vec4f(in.color.b, in.color.r, in.color.g, 1.0); }
    return vec4f(0.0, 0.0, 0.0, 1.0);
}";
    // Added out of order: the stage decides when a pass runs, not when it was added.
    let ids = [
        h.renderer.custom_pass_wgsl("screen.wgsl", screen, Stage::Screen, &[Buf::Final]).unwrap(),
        h.renderer.custom_pass_wgsl("after.wgsl", after, Stage::AfterQuantize, &[Buf::Lit]).unwrap(),
        h.renderer.custom_pass_wgsl("before.wgsl", before, Stage::BeforeQuantize, &[]).unwrap(),
        h.renderer.custom_pass_wgsl("lighting.wgsl", lighting, Stage::AfterLighting, &[Buf::Albedo]).unwrap(),
        h.renderer.custom_pass_wgsl("opaque.wgsl", opaque, Stage::AfterOpaque, &[]).unwrap(),
    ];
    let mut f = begin(&mut h, ground);
    for id in ids {
        f.pass(id);
    }
    h.render();
    let (r, g, b) = (srgb8(linear(188)), srgb8(0.25), srgb8(0.75));
    close(at(&h.renderer.read_final(), W / 2, H / 2), [r, g, b], "final, after the quantize stage");
    let out = h.read_output();
    for (x, y) in [(1, 1), (W, H), (2 * W - 2, 2 * H - 2)] {
        close(at(&out, x, y), [b, r, g], "the window, after the screen stage");
    }
    h.save_output("target/shots/72c/order.png").unwrap();
}

#[test]
fn a_pass_reads_the_buffers_it_names() {
    let (mut h, _) = scene();
    let wall = h.renderer.sprite_from_rows(&["##", "##", "##", "##"], &[('#', 0x40a040)], (0, 0));
    // White where something was drawn, by the depth; red where the distance field puts an
    // occluder within two and a half pixels, which needs the field worked out with lighting off.
    let shader = "
fn custom(in: PassIn) -> vec4f {
    if (sdf_at(in.scene).r < 2.5) { return vec4f(1.0, 0.0, 0.0, 1.0); }
    if (depth_at(in.scene) < 1.0) { return vec4f(1.0, 1.0, 1.0, 1.0); }
    return vec4f(0.0, 0.0, 0.0, 1.0);
}";
    let id = h.renderer.custom_pass_wgsl("reads.wgsl", shader, Stage::BeforeQuantize, &[Buf::Depth, Buf::Sdf]).unwrap();
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    f.sprite(wall, Vec2::new(10.0, 10.0)).layer(1);
    f.sprite(wall, Vec2::new(30.0, 10.0)).layer(1).casts_shadow();
    f.pass(id);
    h.render();
    let img = h.renderer.read_final();
    close(at(&img, 11, 11), [255; 3], "drawn, not an occluder");
    close(at(&img, 3, 3), [0; 3], "nothing drawn");
    close(at(&img, 31, 11), [255, 0, 0], "an occluder");
    close(at(&img, 33, 11), [255, 0, 0], "beside an occluder");
}

#[test]
fn a_broken_shader_is_refused_with_its_message_and_nothing_crashes() {
    let (mut h, ground) = scene();
    let r = &mut h.renderer;
    let syntax = r.custom_pass_wgsl("bad.wgsl", "// a pass\n\nfn custom(in: PassIn) -> vec4f { return in.color }\n", Stage::BeforeQuantize, &[]).unwrap_err();
    assert!(syntax.contains("bad.wgsl:3:"), "names the file and line: {syntax}");
    let types = r.custom_pass_wgsl("types.wgsl", "fn custom(in: PassIn) -> vec4f {\n    return in.uv;\n}\n", Stage::BeforeQuantize, &[]).unwrap_err();
    assert!(types.contains("types.wgsl"), "{types}");
    let missing = r.custom_pass_wgsl("empty.wgsl", "fn other() {}", Stage::AfterQuantize, &[]).unwrap_err();
    assert!(missing.contains("custom"), "says what is missing: {missing}");
    let big = r.custom_pass_wgsl("big.wgsl", "struct Params { a: array<vec4f, 17> };\nfn custom(in: PassIn) -> vec4f { return params.a[0]; }", Stage::BeforeQuantize, &[]).unwrap_err();
    assert!(big.contains("big.wgsl"), "a uniform of more than 256 bytes: {big}");
    let early = r.custom_pass_wgsl("early.wgsl", TINT, Stage::AfterOpaque, &[Buf::Light]).unwrap_err();
    assert!(early.contains("Light"), "a buffer written later in the frame: {early}");
    let file = r.custom_pass(CustomPass { shader: "no/such/shader.wgsl", stage: Stage::Screen, reads: &[] }).unwrap_err();
    assert!(file.contains("no/such/shader.wgsl"), "{file}");
    assert_eq!(r.custom_pass_count(), 0, "nothing was added");
    assert_eq!(r.shader_errors().len(), 6, "{:?}", r.shader_errors());

    // The game goes on, and a good pass after the refusals works.
    let tint = r.custom_pass_wgsl("tint.wgsl", TINT, Stage::BeforeQuantize, &[]).unwrap();
    let mut f = begin(&mut h, ground);
    f.pass(tint).uniform(Tint([0.0, 1.0, 1.0, 1.0]));
    h.render();
    close(at(&h.renderer.read_final(), W / 2, H / 2), [0, 128, 128], "a good pass after them");
    assert_eq!(h.renderer.take_shader_errors().len(), 6);
    assert!(h.renderer.shader_errors().is_empty());
}

#[test]
fn a_pass_from_a_file() {
    let dir = std::env::temp_dir().join(format!("voidlith-72c-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tint.wgsl");
    std::fs::write(&path, TINT).unwrap();
    let (mut h, ground) = scene();
    let id = h.renderer.custom_pass(CustomPass { shader: path.to_str().unwrap(), stage: Stage::AfterQuantize, reads: &[] }).unwrap();
    let mut f = begin(&mut h, ground);
    f.pass(id).uniform(Tint([1.0, 0.0, 0.0, 1.0]));
    h.render();
    close(at(&h.renderer.read_final(), W / 2, H / 2), [128, 0, 0], "after the quantizer");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn each_pass_has_a_row_in_the_gpu_timings() {
    let (mut h, ground) = scene();
    if !h.renderer.gpu.timestamps {
        return;
    }
    h.renderer.settings.gpu_timings = true;
    let a = h.renderer.custom_pass_wgsl("shaders/tint.wgsl", TINT, Stage::BeforeQuantize, &[]).unwrap();
    let b = h.renderer.custom_pass_wgsl("flip", "fn custom(in: PassIn) -> vec4f { return src_at(vec2i(pass_info.size) - 1 - vec2i(in.pixel)); }", Stage::Screen, &[]).unwrap();
    for _ in 0..8 {
        let mut f = begin(&mut h, ground);
        f.pass(a).uniform(Tint([1.0; 4]));
        f.pass(b);
        h.render();
    }
    h.renderer.flush_gpu_times();
    let times = &h.renderer.gpu_times;
    let names: Vec<&str> = times.passes().iter().map(|p| p.name).collect();
    assert_eq!(&names[names.len() - 2..], ["tint", "flip"], "{names:?}");
    for p in &times.passes()[names.len() - 2..] {
        assert!(p.mean_ms > 0.0, "{} was timed: {}", p.name, times);
    }
}

/// The engine shows a refusal on the debug layer, in the colour of its other messages.
#[cfg(feature = "debug-overlay")]
#[test]
fn a_refusal_is_shown_on_screen() {
    #[derive(Clone)]
    struct Broken;
    impl Broken {
        fn init(ctx: &mut Ctx) -> Self {
            let _ = ctx.gfx.custom_pass_wgsl("broken.wgsl", "fn custom(in: PassIn) -> vec4f { return 1; }", Stage::Screen, &[]);
            Broken
        }
    }

    impl Game for Broken {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 4, Broken::init).unwrap();
    h.step();
    let message = |h: &HeadlessGame<Broken>| h.read_output().2.chunks(4).filter(|p| p[..3] == [255, 150, 120]).count();
    h.save_output("target/shots/72c/refused.png").unwrap();
    assert!(message(&h) > 100, "the refusal is on screen");
    h.engine.renderer.take_shader_errors();
    h.step();
    assert_eq!(message(&h), 0, "and gone once taken");
}
