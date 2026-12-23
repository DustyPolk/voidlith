use voidlith::gfx::custom_material::MaterialId;
use voidlith::gfx::frame::{FrameData, SpriteBuilder};
use voidlith::gfx::translucent::Blend;
use voidlith::headless::{Headless, skip_without_gpu};
use voidlith::prelude::*;
use voidlith::sim::workers::{helper_items, set_threads};
use std::collections::HashSet;
use std::sync::Mutex;
use std::thread::ThreadId;

static TAKE_TURNS: Mutex<()> = Mutex::new(());

const ITEMS: usize = 40_000;

#[derive(Copy, Clone)]
struct Look {
    ball: Sprite,
    chip: Sprite,
    material: Option<MaterialId>,
    translucent: bool,
}

fn renderer(threads: usize, max_sprites: usize, max_fx: usize) -> (Headless, Look) {
    let cfg = GfxConfig { virtual_size: (320, 180), guard: 8, max_sprites, max_fx, max_translucent: 2_048, max_material_sprites: 2_048, record_threads: threads, ..Default::default() };
    let mut h = Headless::new(cfg, 1).expect("headless renderer");
    let ball = h.renderer.sprite_from_rows(&[".kkkk.", "kooook", "kowook", "kooook", "kooook", ".kkkk."], &[('k', 0x2a1640), ('o', 0xf07b23), ('w', 0xfdf07a)], (3, 3));
    let chip = h.renderer.sprite_from_rows(&["gg", "gy"], &[('g', 0x30a050), ('y', 0xe0e040)], (1, 1));
    (h, Look { ball, chip, material: None, translucent: false })
}

fn place(i: usize) -> Vec2 {
    let a = i as f32 * 0.618;
    Vec2::new((a * 1.3).sin() * 170.0, (a * 0.7).cos() * 100.0)
}

fn dress(i: usize, look: Look, b: SpriteBuilder<'_>) {
    let mut b = b.layer((i % 7) as u8 + 1).order((i % 3) as u8);
    if i % 7 == 0 {
        b = b.tint(Color::hex(0xff8080));
    }
    if i % 53 == 0 {
        b = b.silhouette(Color::hex(0x40c0ff));
    }
    if i % 13 == 0 {
        b = b.rotate(i as f32 * 0.1).flash(Color::WHITE, 0.5);
    }
    if i % 199 == 0 {
        b = b.contact_shadow(0.5);
    }
    if i % 997 == 0 {
        b = b.treads(6.0);
    }
    if let Some(m) = look.material.filter(|_| i % 19 == 0) {
        b = b.material(m);
    }
    if look.translucent && i % 17 == 0 {
        b.opacity(0.6).translucent(if i % 2 == 0 { Blend::Alpha } else { Blend::Additive });
    }
}

macro_rules! item {
    ($w:expr, $i:expr, $look:expr) => {{
        let (i, look) = ($i, $look);
        if i % 5 != 3 {
            dress(i, look, $w.sprite(look.ball, place(i)));
            if i % 4 == 1 {
                $w.sprite(look.chip, place(i) + Vec2::new(0.0, -4.0)).layer(9).flip_x(i % 2 == 0);
            }
        }
    }};
}

#[derive(PartialEq)]
struct Recorded {
    sprites: Vec<u8>,
    fx: Vec<u8>,
    silhouettes: Vec<u32>,
    dropped: u32,
    translucent: usize,
    materials: usize,
    picture: Vec<u8>,
}

impl std::fmt::Debug for Recorded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} sprites, {} fx, {} silhouettes, {} dropped, {} translucent, {} with a material", self.sprites.len() / 16, self.fx.len() / 128, self.silhouettes.len(), self.dropped, self.translucent, self.materials)
    }
}

fn lists(d: &FrameData) -> (Vec<u8>, Vec<u8>, Vec<u32>) {
    (bytemuck::cast_slice(&d.sprites).to_vec(), bytemuck::cast_slice(&d.fx).to_vec(), d.silhouettes.clone())
}

fn record(h: &mut Headless, look: Look, items: usize, split: bool) -> (Recorded, HashSet<ThreadId>) {
    let drew = Mutex::new(HashSet::new());
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::ZERO);
    f.sprite(look.chip, Vec2::new(-150.0, -80.0)).layer(10).tint(Color::hex(0x8080ff));
    if split {
        f.split_sprites(items, 2, |i, w| {
            if i % 1024 == 0 {
                drew.lock().unwrap().insert(std::thread::current().id());
            }
            item!(w, i, look);
        });
    } else {
        for i in 0..items {
            item!(f, i, look);
        }
    }
    f.sprite(look.chip, Vec2::new(150.0, 80.0)).layer(10).silhouette(Color::hex(0xff0000));
    let (sprites, fx, silhouettes) = lists(f.d);
    drop(f);
    h.render();
    let recorded = Recorded { sprites, fx, silhouettes, dropped: h.renderer.dropped(), translucent: h.renderer.translucent_count(), materials: h.renderer.material_sprite_count(), picture: h.read_output().2 };
    (recorded, drew.into_inner().unwrap())
}

fn same_split_or_not(threads: usize, max_sprites: usize, max_fx: usize, setup: impl Fn(&mut Headless, &mut Look), items: usize) -> Recorded {
    let (mut h, mut look) = renderer(threads, max_sprites, max_fx);
    setup(&mut h, &mut look);
    let (alone, _) = record(&mut h, look, items, false);
    let mut helped = false;
    for _ in 0..20 {
        let (split, drew) = record(&mut h, look, items, true);
        assert_eq!(split, alone, "{threads} threads");
        helped |= drew.len() > 1;
        if helped || threads == 1 {
            break;
        }
    }
    assert!(helped || threads == 1, "no helper drew in 20 frames on {threads} threads");
    alone
}

#[test]
fn a_split_frame_draws_the_same_picture() {
    if skip_without_gpu() {
        return;
    }
    let _turn = TAKE_TURNS.lock().unwrap_or_else(|e| e.into_inner());
    set_threads(8);
    for threads in [1, 2, 4, 8] {
        let r = same_split_or_not(threads, 120_000, 16_384, |_, _| (), ITEMS);
        assert_eq!(r.dropped, 0, "{r:?}");
        assert!(r.silhouettes.len() > 500 && r.fx.len() / 128 > 7_000, "{r:?}");
    }
}

#[test]
fn as_many_threads_as_the_sim_uses_is_at_most_eight() {
    if skip_without_gpu() {
        return;
    }
    let _turn = TAKE_TURNS.lock().unwrap_or_else(|e| e.into_inner());
    set_threads(16);
    let (mut h, look) = renderer(0, 120_000, 16_384);
    let drew = Mutex::new(HashSet::new());
    let mut f = h.renderer.begin_frame();
    f.split_sprites(ITEMS, 1, |i, w| {
        if i % 1024 == 0 {
            drew.lock().unwrap().insert(std::thread::current().id());
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        w.sprite(look.ball, place(i));
    });
    let sprites = f.d.sprites.len();
    drop(f);
    set_threads(0);
    let threads = drew.into_inner().unwrap().len();
    assert!((2..=8).contains(&threads), "{threads} threads drew");
    assert_eq!(sprites, ITEMS);
}

#[test]
fn translucent_and_material_sprites_split_the_same() {
    if skip_without_gpu() {
        return;
    }
    let _turn = TAKE_TURNS.lock().unwrap_or_else(|e| e.into_inner());
    set_threads(8);
    const SHIFT: &str = "fn material(in: MaterialIn) -> MaterialOut { var out = standard(in); out.albedo = in.color * 0.5; return out; }";
    let r = same_split_or_not(
        4,
        120_000,
        16_384,
        |h, look| {
            look.material = Some(h.renderer.material_wgsl("shift.wgsl", SHIFT).expect("material"));
            look.translucent = true;
        },
        ITEMS,
    );
    assert!(r.translucent > 1_000 && r.materials > 1_000, "{r:?}");
}

#[test]
fn overflow_drops_the_same_count_split_or_not() {
    if skip_without_gpu() {
        return;
    }
    let _turn = TAKE_TURNS.lock().unwrap_or_else(|e| e.into_inner());
    set_threads(8);
    for (max_sprites, max_fx, items) in [(30_000, 16_384, ITEMS), (120_000, 3_000, ITEMS), (120_000, 16_384, 80_000), (30_000, 2_000, 80_000)] {
        let r = same_split_or_not(
            8,
            max_sprites,
            max_fx,
            |h, look| {
                look.material = Some(h.renderer.material_wgsl("plain.wgsl", "fn material(in: MaterialIn) -> MaterialOut { return standard(in); }").expect("material"));
                look.translucent = true;
            },
            items,
        );
        assert!(r.dropped > 0, "{max_sprites} sprites, {max_fx} fx, {items} items: {r:?}");
    }
}

#[test]
fn a_split_with_no_helpers_runs_in_turn() {
    if skip_without_gpu() {
        return;
    }
    let _turn = TAKE_TURNS.lock().unwrap_or_else(|e| e.into_inner());
    set_threads(1);
    let (mut h, look) = renderer(8, 120_000, 16_384);
    let (alone, _) = record(&mut h, look, ITEMS, false);
    let before = helper_items();
    let (split, drew) = record(&mut h, look, ITEMS, true);
    assert_eq!(split, alone);
    assert_eq!((helper_items() - before, drew.len()), (0, 1), "a helper drew with one thread allowed");
    set_threads(0);
}
