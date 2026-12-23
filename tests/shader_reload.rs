//! Includes, and reloading shaders (SPEC.md section 10.4): saving
//! the file of a custom pass or a material, or a file it includes, compiles it again; saving
//! one of the engine's own shaders builds the engine's pipelines again, and the materials on
//! them; a broken edit keeps the old pipelines and says where it is broken.

use voidlith::assets::Assets;
use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::custom_material::MaterialId;
use voidlith::gfx::custom::{CustomPass, PassId, Stage};
use std::path::{Path, PathBuf};

const W: u32 = 48;
const H: u32 = 24;
const GUARD: u32 = 8;

/// A folder of its own for each test, emptied when the test ends.
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("voidlith-72e-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    fn write(&self, name: &str, text: &str) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_string()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scene() -> (Headless, Sprite) {
    let cfg = GfxConfig { virtual_size: (W, H), guard: GUARD, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 2).unwrap();
    let (gw, gh) = (W + 2 * GUARD, H + 2 * GUARD);
    let rgba: Vec<u8> = (0..gw * gh).flat_map(|_| [128, 128, 128, 255]).collect();
    let ground = h.renderer.add_sprite(gw, gh, &rgba, None, (0, 0)).unwrap();
    (h, ground)
}

/// The colour at the centre of the final picture, with the pass `id` asked for if given.
fn centre(h: &mut Headless, ground: Sprite, pass: Option<PassId>, material: Option<MaterialId>) -> [u8; 3] {
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    let s = f.sprite(ground, Vec2::splat(-(GUARD as f32))).layer(1);
    if let Some(m) = material {
        s.material(m);
    }
    if let Some(p) = pass {
        f.pass(p);
    }
    h.render();
    let img = h.renderer.read_final();
    let i = (((H / 2) * img.0 + W / 2) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

/// A pass that keeps one channel of the picture: 0 red, 1 green, 2 blue. Each text is a
/// different length, so a save is seen however coarse the file system's clock.
fn keep(channel: usize) -> String {
    let mask = ["vec3f(1.0, 0.0, 0.0)", "vec3f(0.0, 1.0, 0.0)", "vec3f(0.0, 0.0, 1.0)"][channel];
    format!("{}fn custom(in: PassIn) -> vec4f {{\n    return vec4f(in.color.rgb * {mask}, in.color.a);\n}}\n", "// keep\n".repeat(channel + 1))
}

#[test]
fn saving_a_pass_file_changes_the_picture() {
    let dir = Dir::new("pass");
    let path = dir.write("keep.wgsl", &keep(0));
    let (mut h, ground) = scene();
    let id = h.renderer.custom_pass(CustomPass { shader: &path, stage: Stage::AfterQuantize, reads: &[] }).unwrap();
    assert_eq!(centre(&mut h, ground, Some(id), None), [128, 0, 0]);
    h.save_output("target/shots/72e/before.png").unwrap();

    let mut assets = Assets::default();
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0, "nothing saved, nothing compiled");
    dir.write("keep.wgsl", &keep(1));
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(centre(&mut h, ground, Some(id), None), [0, 128, 0], "the same id draws the new text");
    h.save_output("target/shots/72e/after.png").unwrap();
    assert!(assets.take_errors().is_empty());
    assert_eq!(h.renderer.custom_pass_count(), 1, "the pass was replaced, not added");
}

#[test]
fn a_broken_edit_keeps_the_old_pipeline_and_says_where() {
    let dir = Dir::new("broken");
    let path = dir.write("keep.wgsl", &keep(0));
    let (mut h, ground) = scene();
    let id = h.renderer.custom_pass(CustomPass { shader: &path, stage: Stage::AfterQuantize, reads: &[] }).unwrap();
    let mut assets = Assets::default();

    dir.write("keep.wgsl", "// broken\n\nfn custom(in: PassIn) -> vec4f { return in.color }\n");
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0);
    let errors = assets.take_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("the old one stays") && errors[0].contains("keep.wgsl:3:"), "names the file and line: {}", errors[0]);
    assert_eq!(h.renderer.shader_errors(), errors.as_slice(), "and is kept for the screen");
    assert_eq!(centre(&mut h, ground, Some(id), None), [128, 0, 0], "the old pipeline still draws");
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0, "and it is not tried again until saved again");
    assert!(assets.take_errors().is_empty());

    dir.write("keep.wgsl", &keep(2));
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(centre(&mut h, ground, Some(id), None), [0, 0, 128], "fixed");
    assert!(h.renderer.shader_errors().is_empty(), "a good reload takes its messages off the screen");
}

/// A material that colours what it draws by `my_tone()`, which an included file defines.
const MATERIAL: &str = "#include \"lib/shade.wgsl\"
fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    out.albedo = my_tone();
    out.lit = false;
    return out;
}
";
/// A pass that writes `my_tone()` where the picture is drawn.
const PASS: &str = "#include \"lib/shade.wgsl\"
fn custom(in: PassIn) -> vec4f { return vec4f(my_tone(), 1.0); }
";

fn shade(rgb: [f32; 3]) -> String {
    format!("fn my_tone() -> vec3f {{ return vec3f({:.1}, {:.1}, {:.1}); }}\n", rgb[0], rgb[1], rgb[2])
}

#[test]
fn an_included_files_edit_rebuilds_every_shader_that_includes_it() {
    let dir = Dir::new("include");
    std::fs::create_dir_all(dir.0.join("lib")).unwrap();
    dir.write("lib/shade.wgsl", &shade([1.0, 0.0, 0.0]));
    let mat_path = dir.write("paint.wgsl", MATERIAL);
    let pass_path = dir.write("fill.wgsl", PASS);
    let (mut h, ground) = scene();
    let mat = h.renderer.material(&mat_path).unwrap();
    let pass = h.renderer.custom_pass(CustomPass { shader: &pass_path, stage: Stage::AfterQuantize, reads: &[] }).unwrap();
    assert_eq!(centre(&mut h, ground, None, Some(mat)), [255, 0, 0], "the material includes the file");
    assert_eq!(centre(&mut h, ground, Some(pass), None), [255, 0, 0], "so does the pass");

    dir.write("lib/shade.wgsl", &shade([0.0, 0.0, 1.0]));
    let done = h.renderer.reload_shaders();
    assert!(done.errors.is_empty(), "{:?}", done.errors);
    assert_eq!(done.reloaded.len(), 2, "both were compiled again: {:?}", done.reloaded);
    assert_eq!(centre(&mut h, ground, None, Some(mat)), [0, 0, 255]);
    assert_eq!(centre(&mut h, ground, Some(pass), None), [0, 0, 255]);

    // A mistake in the included file is reported at its own file and line.
    dir.write("lib/shade.wgsl", "// shade\nfn my_tone() -> vec3f { return vec3f(1.0) }\n");
    let done = h.renderer.reload_shaders();
    assert!(done.reloaded.is_empty());
    assert_eq!(done.errors.len(), 2, "{:?}", done.errors);
    for e in &done.errors {
        let at = Path::new("lib").join("shade.wgsl:2:");
        assert!(e.contains(at.to_str().unwrap()), "names the included file and its line: {e}");
    }
    assert_eq!(centre(&mut h, ground, None, Some(mat)), [0, 0, 255], "the old material stays");
}

#[test]
fn an_include_that_cannot_be_read_is_refused_and_watched() {
    let dir = Dir::new("missing");
    let path = dir.write("fill.wgsl", PASS);
    let (mut h, _) = scene();
    let e = h.renderer.custom_pass(CustomPass { shader: &path, stage: Stage::AfterQuantize, reads: &[] }).unwrap_err();
    assert!(e.contains("fill.wgsl:1: cannot include") && e.contains("shade.wgsl"), "{e}");
    assert_eq!(h.renderer.custom_pass_count(), 0);

    // A shader built into the game finds its includes from the working folder.
    let e = h.renderer.custom_pass_wgsl("inline.wgsl", "#include \"no/such/file.wgsl\"\n", Stage::Screen, &[]).unwrap_err();
    assert!(e.contains("inline.wgsl:1: cannot include no/such/file.wgsl"), "{e}");
}

/// With `HotReload::enabled` on, the engine looks twice a second; the message of a broken
/// edit shows on the debug layer.
#[test]
fn the_engine_reloads_a_saved_shader_by_itself() {
    let dir = Dir::new("engine");
    let path = dir.write("keep.wgsl", &keep(0));
    #[derive(Clone)]
    struct Reloads {
        pass: PassId,
        ground: Sprite,
    }
    thread_local! { static PATH: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) }; }
    PATH.with(|p| *p.borrow_mut() = path.clone());
    impl Reloads {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.hot_reload.enabled = true;
            let path = PATH.with(|p| p.borrow().clone());
            let pass = ctx.gfx.custom_pass(CustomPass { shader: &path, stage: Stage::AfterQuantize, reads: &[] }).unwrap();
            let rgba: Vec<u8> = (0..64 * 64).flat_map(|_| [128, 128, 128, 255]).collect();
            let ground = ctx.gfx.add_sprite(64, 64, &rgba, None, (0, 0)).unwrap();
            Reloads { pass, ground }
        }
    }

    impl Game for Reloads {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(16.0, 16.0));
            f.sprite(self.ground, Vec2::splat(-16.0)).layer(1);
            f.pass(self.pass);
        }
    }
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (32, 32), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Reloads::init).unwrap();
    let mid = |h: &HeadlessGame<Reloads>| {
        let img = h.engine.renderer.read_final();
        let i = ((16 * img.0 + 16) * 4) as usize;
        [img.2[i], img.2[i + 1], img.2[i + 2]]
    };
    h.step();
    assert_eq!(mid(&h), [128, 0, 0]);
    dir.write("keep.wgsl", &keep(1));
    for _ in 0..31 {
        h.step();
    }
    assert_eq!(mid(&h), [0, 128, 0], "reloaded within half a second");

    dir.write("keep.wgsl", "fn custom(in: PassIn) -> vec4f { return 1; }\n");
    for _ in 0..31 {
        h.step();
    }
    assert_eq!(mid(&h), [0, 128, 0], "a broken save keeps the old pass");
    let errors = h.engine.assets.take_errors();
    assert!(errors.len() == 1 && errors[0].contains("keep.wgsl:1:"), "{errors:?}");
    #[cfg(feature = "debug-overlay")]
    {
        let message = h.read_output().2.chunks(4).filter(|p| p[..3] == [255, 150, 120]).count();
        assert!(message > 20, "the message is on the debug layer");
    }
}

/// A copy of the engine's `shaders/` folder, which the renderer is told to read from.
fn engine_copy(tag: &str) -> Dir {
    let dir = Dir::new(tag);
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders");
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), dir.0.join(e.file_name())).unwrap();
    }
    dir
}

/// Replaces `from` with `to` in the copy's file `name`, which must hold it.
fn edit(dir: &Dir, name: &str, from: &str, to: &str) {
    let text = std::fs::read_to_string(dir.0.join(name)).unwrap();
    assert!(text.contains(from), "{name} holds {from:?}");
    dir.write(name, &text.replacen(from, to, 1));
}

/// The plain quantizer's way out when there is no palette, which the tests below change.
const QUANTIZE_OUT: &str = "if (g.params2.x < 0.5) { return vec4f(c, 1.0); }";

#[test]
fn the_checkout_s_shaders_folder_is_watched() {
    let (h, _) = scene();
    let dir = h.renderer.engine_shader_dir().expect("built from a checkout");
    assert!(dir.join("quantize.wgsl").is_file(), "{}", dir.display());
}

#[test]
fn saving_an_engine_shader_changes_the_picture() {
    let dir = engine_copy("engine-save");
    let (mut h, ground) = scene();
    h.renderer.set_engine_shader_dir(Some(dir.0.clone()));
    let done = h.renderer.reload_shaders();
    assert!(done.reloaded.is_empty() && done.errors.is_empty(), "a copy of the same text rebuilds nothing: {done:?}");
    assert_eq!(centre(&mut h, ground, None, None), [128, 128, 128]);
    h.save_output("target/shots/72f/before.png").unwrap();

    // The quantizer keeps only red.
    edit(&dir, "quantize.wgsl", QUANTIZE_OUT, "if (g.params2.x < 0.5) { return vec4f(c.r, 0.0, 0.0, 1.0); }");
    let done = h.renderer.reload_shaders();
    assert!(done.errors.is_empty(), "{:?}", done.errors);
    assert_eq!(done.reloaded.len(), 1, "{:?}", done.reloaded);
    assert!(done.reloaded[0].ends_with("quantize.wgsl"), "{:?}", done.reloaded);
    assert_eq!(centre(&mut h, ground, None, None), [128, 0, 0], "the new quantizer draws");
    h.save_output("target/shots/72f/after.png").unwrap();
    assert!(h.renderer.reload_shaders().reloaded.is_empty(), "and it is not built again until saved again");
}

#[test]
fn a_materials_engine_text_is_rebuilt_with_the_engine() {
    let dir = engine_copy("engine-material");
    let (mut h, ground) = scene();
    h.renderer.set_engine_shader_dir(Some(dir.0.clone()));
    let mat = h.renderer.material_wgsl("yellow.wgsl", "fn material(in: MaterialIn) -> MaterialOut {\n    var out = standard(in);\n    out.albedo = vec3f(1.0, 1.0, 0.0);\n    out.lit = false;\n    return out;\n}\n").unwrap();
    assert_eq!(centre(&mut h, ground, None, Some(mat)), [255, 255, 0]);

    // The sprite shader drops red from what every sprite writes, the material's too.
    edit(&dir, "sprite.wgsl", "out.albedo = vec4f(m.albedo,", "out.albedo = vec4f(m.albedo * vec3f(0.0, 1.0, 1.0),");
    let done = h.renderer.reload_shaders();
    assert!(done.errors.is_empty(), "{:?}", done.errors);
    assert!(done.reloaded.iter().any(|n| n.ends_with("sprite.wgsl")) && done.reloaded.iter().any(|n| n == "yellow.wgsl"), "{:?}", done.reloaded);
    assert_eq!(centre(&mut h, ground, None, Some(mat)), [0, 255, 0], "the material is built on the new sprite shader");
    assert_eq!(centre(&mut h, ground, None, None), [0, 128, 128], "and so is the plain sprite");
}

#[test]
fn a_broken_engine_shader_keeps_the_old_pipelines_and_says_where() {
    let dir = engine_copy("engine-broken");
    let (mut h, ground) = scene();
    h.renderer.set_engine_shader_dir(Some(dir.0.clone()));
    let text = std::fs::read_to_string(dir.0.join("quantize.wgsl")).unwrap();
    let line = text.lines().position(|l| l.contains(QUANTIZE_OUT)).unwrap() + 1;
    edit(&dir, "quantize.wgsl", QUANTIZE_OUT, "if (g.params2.x < 0.5) { return vec4f(c, 1.0) }");
    let done = h.renderer.reload_shaders();
    assert!(done.reloaded.is_empty(), "{:?}", done.reloaded);
    assert_eq!(done.errors.len(), 1, "{:?}", done.errors);
    let e = &done.errors[0];
    assert!(e.contains("the old ones stay") && e.contains(&format!("quantize.wgsl:{line}:")), "names the file and line: {e}");
    assert_eq!(h.renderer.shader_errors(), done.errors.as_slice(), "and is kept for the screen");
    assert_eq!(centre(&mut h, ground, None, None), [128, 128, 128], "the old quantizer still draws");
    assert!(h.renderer.reload_shaders().errors.is_empty(), "not tried again until saved again");

    // Another file saved meanwhile is built with the last text that compiled, not the broken one.
    edit(&dir, "upscale.wgsl", "fn fs(", "// saved\nfn fs(");
    let done = h.renderer.reload_shaders();
    assert!(done.errors.is_empty() && done.reloaded.len() == 1, "{done:?}");

    edit(&dir, "quantize.wgsl", "return vec4f(c, 1.0) }", "return vec4f(0.0, c.g, 0.0, 1.0); }");
    let done = h.renderer.reload_shaders();
    assert!(done.errors.is_empty(), "{:?}", done.errors);
    assert_eq!(centre(&mut h, ground, None, None), [0, 128, 0], "fixed");
    assert!(h.renderer.shader_errors().is_empty(), "a good reload takes the message off the screen");
}
