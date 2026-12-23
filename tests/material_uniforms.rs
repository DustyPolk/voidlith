//! Per-material 256-byte Material Uniforms (`@group(3) @binding(0)`, SPEC.md section 10.3)
//! and `StaticBatch` custom materials.

use bytemuck::{Pod, Zeroable};
use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::batch::StaticBatch;
use voidlith::gfx::custom_material::MATERIAL_UNIFORM_BYTES;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::PathBuf;

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

struct CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

const W: u32 = 64;
const H: u32 = 32;

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct TintParams {
    color: [f32; 4],
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct FullParams {
    slots: [[f32; 4]; 16],
}

const _: () = assert!(std::mem::size_of::<FullParams>() == MATERIAL_UNIFORM_BYTES);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("voidlith-t5-mat-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn write(&self, name: &str, text: &str) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn renderer() -> Headless {
    let cfg = GfxConfig {
        virtual_size: (W, H),
        guard: 8,
        max_sprites: 256,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

fn solid(h: &mut Headless, w: u32, hgt: u32, rgb: [u8; 3]) -> Sprite {
    let px: Vec<u8> = (0..w * hgt).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    h.renderer.add_sprite(w, hgt, &px, None, (0, 0)).unwrap()
}

fn at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn shot(h: &mut Headless, camera: Vec2, draw: impl FnOnce(&mut Frame)) -> (u32, u32, Vec<u8>) {
    let mut f = h.renderer.begin_frame();
    f.camera(camera);
    draw(&mut f);
    h.render();
    h.renderer.read_final()
}

const PARAMS_TINT: &str = "
struct Params {
    color: vec4f,
};
fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    out.albedo = params.color.rgb;
    out.lit = false;
    return out;
}
";

const NO_PARAMS_GREEN: &str = "
fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    out.albedo = vec3f(0.0, 1.0, 0.0);
    out.lit = false;
    return out;
}
";

/// Frame sprites using a custom material with `struct Params` start zero-initialized,
/// respond to `Frame::material_uniform` across frames, and persist values uploaded via
/// `Renderer::set_material_uniform` without needing per-frame updates.
#[test]
fn frame_sprite_material_uniform_and_renderer_persistence() {
    let mut h = renderer();
    let mat = h.renderer.material_wgsl("params_tint.wgsl", PARAMS_TINT).unwrap();
    let s = solid(&mut h, 12, 12, [200, 200, 200]);
    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    // Zero-initialized before any uniform is set.
    let img0 = shot(&mut h, cam, |f| {
        f.sprite(s, Vec2::new(26.0, 10.0)).layer(2).material(mat);
    });
    assert_eq!(at(&img0, 32, 16), [0, 0, 0], "initial Material Uniform is zero-initialized");

    // Per-frame Frame::material_uniform updates the colour across consecutive frames.
    let img1 = shot(&mut h, cam, |f| {
        f.material_uniform(mat, TintParams { color: [1.0, 0.0, 0.0, 1.0] });
        f.sprite(s, Vec2::new(26.0, 10.0)).layer(2).material(mat);
    });
    assert_eq!(at(&img1, 32, 16), [255, 0, 0]);

    let img2 = shot(&mut h, cam, |f| {
        f.material_uniform(mat, TintParams { color: [0.0, 0.0, 1.0, 1.0] });
        f.sprite(s, Vec2::new(26.0, 10.0)).layer(2).material(mat);
    });
    assert_eq!(at(&img2, 32, 16), [0, 0, 255]);

    // Renderer::set_material_uniform persists across multiple frames with no per-frame calls.
    h.renderer.set_material_uniform(mat, TintParams { color: [0.0, 1.0, 0.0, 1.0] });
    for frame in 0..3 {
        let img = shot(&mut h, cam, |f| {
            f.sprite(s, Vec2::new(26.0, 10.0)).layer(2).material(mat);
        });
        assert_eq!(at(&img, 32, 16), [0, 255, 0], "frame {frame}: set_material_uniform must persist");
    }

    // Frame::material_uniform overrides set_material_uniform and persists on the next frame.
    let img3 = shot(&mut h, cam, |f| {
        f.material_uniform(mat, TintParams { color: [1.0, 1.0, 0.0, 1.0] });
        f.sprite(s, Vec2::new(26.0, 10.0)).layer(2).material(mat);
    });
    assert_eq!(at(&img3, 32, 16), [255, 255, 0]);

    let img4 = shot(&mut h, cam, |f| {
        f.sprite(s, Vec2::new(26.0, 10.0)).layer(2).material(mat);
    });
    assert_eq!(at(&img4, 32, 16), [255, 255, 0], "last Frame::material_uniform persists");
}

/// Full 256-byte `Params` compiles and reads the final slot, while oversized `Params` (> 256 B)
/// is refused cleanly at compile time and user WGSL error lines stay exact.
#[test]
fn material_uniform_size_bounds_and_exact_error_lines() {
    let mut h = renderer();
    let full_wgsl = "
struct Params {
    slots: array<vec4f, 16>,
};
fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    out.albedo = params.slots[15].rgb;
    out.lit = false;
    return out;
}
";
    let mat = h.renderer.material_wgsl("full256.wgsl", full_wgsl).unwrap();
    let mut payload = FullParams::zeroed();
    payload.slots[15] = [1.0, 0.0, 1.0, 1.0];
    h.renderer.set_material_uniform(mat, payload);
    let s = solid(&mut h, 12, 12, [200, 200, 200]);
    let img = shot(&mut h, Vec2::new(W as f32 * 0.5, H as f32 * 0.5), |f| {
        f.sprite(s, Vec2::new(26.0, 10.0)).layer(2).material(mat);
    });
    assert_eq!(at(&img, 32, 16), [255, 0, 255], "reads slot 15 at byte offset 240..256");

    // > 256 bytes is refused cleanly at compile time (rule R10).
    let oversized = "
struct Params {
    slots: array<vec4f, 17>,
};
fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    out.albedo = params.slots[16].rgb;
    return out;
}
";
    let err = h.renderer.material_wgsl("too_big.wgsl", oversized).unwrap_err();
    assert!(err.starts_with("material refused: too_big.wgsl:"), "oversized Params must be refused: {err}");

    // Line numbers in user WGSL errors remain exact when `struct Params` is present.
    let broken = "struct Params { color: vec4f };\nfn material(in: MaterialIn) -> MaterialOut {\n    return standard(in)\n}\n";
    let err = h.renderer.material_wgsl("broken_params.wgsl", broken).unwrap_err();
    assert!(err.contains("broken_params.wgsl:4:"), "error line must remain exact: {err}");
}

/// Tile layers using a custom material with `struct Params` read the same Material Uniform as
/// sprites, while plain layers and materials without `struct Params` stay unaffected.
#[test]
fn tile_layer_material_reads_material_uniform_and_no_params_is_compatible() {
    let mut h = renderer();
    let mat_params = h.renderer.material_wgsl("tile_params.wgsl", PARAMS_TINT).unwrap();
    let mat_plain = h.renderer.material_wgsl("tile_no_params.wgsl", NO_PARAMS_GREEN).unwrap();
    let tile = solid(&mut h, 8, 8, [40, 80, 160]);

    let (cols, rows) = (8usize, 4usize);
    let mut top = vec![0u32; cols * rows];
    let mut mid = vec![0u32; cols * rows];
    let mut bot = vec![0u32; cols * rows];
    for x in 0..cols {
        top[x] = encode_cell(Some(tile), 0, false);
        mid[cols + x] = encode_cell(Some(tile), 0, false);
        bot[2 * cols + x] = encode_cell(Some(tile), 0, false);
    }
    let layers = vec![
        LayerDesc {
            name: "params".into(),
            layer: 2,
            cells: top,
            material: Some(mat_params),
            ..Default::default()
        },
        LayerDesc {
            name: "no_params".into(),
            layer: 2,
            cells: mid,
            material: Some(mat_plain),
            ..Default::default()
        },
        LayerDesc {
            name: "plain".into(),
            layer: 2,
            cells: bot,
            ..Default::default()
        },
    ];
    h.world.add_tilemap(Vec2::ZERO, (cols as u32, rows as u32), (8, 8), layers, Vec::new());

    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);
    h.renderer.set_material_uniform(mat_params, TintParams { color: [1.0, 0.0, 0.0, 1.0] });
    let img_a = shot(&mut h, cam, |_| {});
    assert_eq!(at(&img_a, 12, 4), [255, 0, 0], "tile layer reads set_material_uniform");
    assert_eq!(at(&img_a, 12, 12), [0, 255, 0], "material without Params stays backwards-compatible");
    assert_eq!(at(&img_a, 12, 20), [40, 80, 160], "plain tile layer unchanged");

    // Frame::material_uniform updates both the tile layer and a frame sprite sharing the material.
    let img_b = shot(&mut h, cam, |f| {
        f.material_uniform(mat_params, TintParams { color: [0.0, 0.0, 1.0, 1.0] });
        f.sprite(tile, Vec2::new(12.0, 24.0)).layer(3).material(mat_params);
    });
    assert_eq!(at(&img_b, 12, 4), [0, 0, 255], "tile layer updates from Frame::material_uniform");
    assert_eq!(at(&img_b, 14, 26), [0, 0, 255], "frame sprite shares the same Material Uniform");
    assert_eq!(at(&img_b, 12, 12), [0, 255, 0]);
    assert_eq!(at(&img_b, 12, 20), [40, 80, 160]);
}

/// `StaticBatch` combining plain sprites and two different custom materials across multiple
/// chunks renders accurately under camera culling, responds to `Frame::material_uniform`,
/// keeps silhouettes working, honours last `.material()` call, and clears cleanly.
#[test]
fn static_batch_mixed_materials_culling_uniforms_and_silhouettes() {
    let mut h = renderer();
    let mat_a = h.renderer.material_wgsl("batch_a.wgsl", PARAMS_TINT).unwrap();
    let mat_b = h.renderer.material_wgsl("batch_b.wgsl", PARAMS_TINT).unwrap();
    let s = solid(&mut h, 10, 10, [180, 180, 180]);
    let wall = solid(&mut h, 10, 10, [50, 50, 50]);

    // Build a batch spanning two separate chunks (chunk 0 near x=0..64, chunk 2 near x=512..576).
    let mut batch = StaticBatch::new();
    // Chunk 0: plain sprite, mat_a sprite (calling .material twice -> keeps mat_a), mat_b sprite,
    // plus a mat_a sprite with a silhouette behind a nearer plain wall sprite.
    batch.sprite(s, Vec2::new(4.0, 10.0)).layer(2);
    batch.sprite(s, Vec2::new(18.0, 10.0)).layer(2).material(mat_b).material(mat_a);
    batch.sprite(s, Vec2::new(32.0, 10.0)).layer(2).material(mat_b);
    batch.sprite(s, Vec2::new(46.0, 10.0)).layer(2).material(mat_a).silhouette(Color::rgb8(0, 255, 255));
    batch.sprite(wall, Vec2::new(46.0, 10.0)).layer(5);

    // Chunk 2 (x = 512..576): same trio in a distant chunk to verify per-material chunk culling.
    batch.sprite(s, Vec2::new(516.0, 10.0)).layer(2);
    batch.sprite(s, Vec2::new(530.0, 10.0)).layer(2).material(mat_a);
    batch.sprite(s, Vec2::new(544.0, 10.0)).layer(2).material(mat_b);

    let batch_id = h.renderer.static_batch(&batch).unwrap();

    // View chunk 0 with mat_a = red, mat_b = blue.
    let cam0 = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);
    let img0 = shot(&mut h, cam0, |f| {
        f.material_uniform(mat_a, TintParams { color: [1.0, 0.0, 0.0, 1.0] });
        f.material_uniform(mat_b, TintParams { color: [0.0, 0.0, 1.0, 1.0] });
    });
    assert_eq!(at(&img0, 8, 14), [180, 180, 180], "plain batch sprite");
    assert_eq!(at(&img0, 22, 14), [255, 0, 0], "mat_a sprite (last .material() wins)");
    assert_eq!(at(&img0, 36, 14), [0, 0, 255], "mat_b sprite");
    assert_eq!(at(&img0, 50, 14), [0, 255, 255], "silhouette still draws over nearer wall on material batch sprite");

    // Pan to chunk 2 and swap uniforms via Frame::material_uniform.
    let cam2 = Vec2::new(512.0 + W as f32 * 0.5, H as f32 * 0.5);
    let img2 = shot(&mut h, cam2, |f| {
        f.material_uniform(mat_a, TintParams { color: [0.0, 1.0, 0.0, 1.0] });
        f.material_uniform(mat_b, TintParams { color: [1.0, 1.0, 0.0, 1.0] });
    });
    assert_eq!(at(&img2, 8, 14), [180, 180, 180], "chunk 2 plain sprite");
    assert_eq!(at(&img2, 22, 14), [0, 255, 0], "chunk 2 mat_a responds to Frame::material_uniform");
    assert_eq!(at(&img2, 36, 14), [255, 255, 0], "chunk 2 mat_b responds to Frame::material_uniform");

    // Pan far away: every material and plain grid is culled.
    let _ = shot(&mut h, Vec2::new(2000.0, 2000.0), |_| {});
    assert_eq!(h.renderer.batch_chunks_drawn(), (0, 0), "distant camera culls all chunks");

    // Reusing StaticBatch after clear() drops previous material marks cleanly.
    h.renderer.remove_batch(batch_id);
    batch.clear();
    batch.sprite(s, Vec2::new(18.0, 10.0)).layer(2);
    h.renderer.static_batch(&batch).unwrap();
    let img_cleared = shot(&mut h, cam0, |_| {});
    assert_eq!(at(&img_cleared, 22, 14), [180, 180, 180], "StaticBatch::clear() drops old material assignments");
}

/// Hot-reloading a file-backed material updates an existing `StaticBatch` live, including
/// adding `struct Params` to a material that originally had none and then removing it again.
#[test]
fn static_batch_material_hot_reload_adds_and_removes_params() {
    let dir = TempDir::new("batch-reload");
    let mat_path = dir.write("live.wgsl", NO_PARAMS_GREEN);

    let mut h = renderer();
    let mat = h.renderer.material(&mat_path).unwrap();
    let s = solid(&mut h, 16, 16, [120, 120, 120]);
    let mut batch = StaticBatch::new();
    batch.sprite(s, Vec2::new(24.0, 8.0)).layer(2).material(mat);
    h.renderer.static_batch(&batch).unwrap();

    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);
    let img0 = shot(&mut h, cam, |_| {});
    assert_eq!(at(&img0, 32, 16), [0, 255, 0], "initial no-Params material draws green");

    // Edit file on disk to ADD `struct Params` and read `params.color`.
    dir.write("live.wgsl", PARAMS_TINT);
    let reload = h.renderer.reload_shaders();
    assert!(reload.errors.is_empty(), "reload failed: {:?}", reload.errors);
    assert_eq!(reload.reloaded.len(), 1);

    let img1 = shot(&mut h, cam, |f| {
        f.material_uniform(mat, TintParams { color: [1.0, 0.0, 1.0, 1.0] });
    });
    assert_eq!(at(&img1, 32, 16), [255, 0, 255], "StaticBatch picks up newly added struct Params live");

    // Edit file on disk to REMOVE `struct Params` and return solid blue.
    dir.write(
        "live.wgsl",
        "fn material(in: MaterialIn) -> MaterialOut {\n    var out = standard(in);\n    out.albedo = vec3f(0.0, 0.0, 1.0);\n    out.lit = false;\n    return out;\n}\n",
    );
    let reload = h.renderer.reload_shaders();
    assert!(reload.errors.is_empty(), "reload removing Params failed: {:?}", reload.errors);
    assert_eq!(reload.reloaded.len(), 1);

    let img2 = shot(&mut h, cam, |_| {});
    assert_eq!(at(&img2, 32, 16), [0, 0, 255], "StaticBatch picks up reload removing struct Params");
}

/// Steady-state `Frame::material_uniform` + `StaticBatch` custom-material recording performs
/// zero heap allocations (rule R4).
#[test]
fn steady_state_material_uniform_and_static_batch_do_not_allocate() {
    let mut h = renderer();
    let mat_a = h.renderer.material_wgsl("alloc_a.wgsl", PARAMS_TINT).unwrap();
    let mat_b = h.renderer.material_wgsl("alloc_b.wgsl", PARAMS_TINT).unwrap();
    let s = solid(&mut h, 8, 8, [200, 200, 200]);

    let mut batch = StaticBatch::new();
    for i in 0..32 {
        let pos = Vec2::new((i % 8) as f32 * 8.0, (i / 8) as f32 * 8.0);
        let b = batch.sprite(s, pos).layer(2);
        match i % 3 {
            1 => {
                b.material(mat_a);
            }
            2 => {
                b.material(mat_b);
            }
            _ => {}
        }
    }
    h.renderer.static_batch(&batch).unwrap();

    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);
    let record = |r: &mut Renderer, step: u32| {
        let mut f = r.begin_frame();
        f.camera(cam);
        let t = (step % 10) as f32 * 0.1;
        f.material_uniform(mat_a, TintParams { color: [t, 1.0 - t, 0.0, 1.0] });
        f.material_uniform(mat_b, TintParams { color: [0.0, t, 1.0 - t, 1.0] });
        f.sprite(s, Vec2::new(10.0, 10.0)).layer(3).material(mat_a);
    };

    // Warm up GPU buffers and FrameData.
    record(&mut h.renderer, 0);
    h.render();

    let mut allocs = 0u64;
    for step in 1..=20 {
        let before = ALLOCATIONS.with(|c| c.get());
        record(&mut h.renderer, step);
        allocs += ALLOCATIONS.with(|c| c.get()) - before;
        // Render outside the CPU recording counter so wgpu's internal submit allocations are excluded.
        h.render();
    }
    assert_eq!(allocs, 0, "Frame::material_uniform + StaticBatch recording allocated {allocs} times");
}
