//! Colour cycling (SPEC.md section 9.15): a ramp of the palette rotates where
//! sprites, tile layers and terrain are painted with its colours, on the world's ticks, and
//! the glow moves with the colour, so the light of the scene moves too.

use voidlith::headless::{Headless, HeadlessGame, save_png};
use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::prelude::*;
use voidlith::gfx::{BufferView, Gi};
use voidlith::world::cycles::Cycle;

/// An image as read back: width, height and RGBA bytes.
type Image = (u32, u32, Vec<u8>);

const W: u32 = 64;
const H: u32 = 32;

/// The ramp that cycles, dark to light, and two greys in no ramp.
const RAMP: [u32; 4] = [0x301008, 0x803010, 0xd06020, 0xffd060];
const GREY: u32 = 0x606060;
const DARK: u32 = 0x202020;

fn palette() -> Palette {
    Palette::from_hex(&[RAMP[0], RAMP[1], RAMP[2], RAMP[3], GREY, DARK]).with_ramps(&[&RAMP, &[DARK, GREY]])
}

fn rgba(hex: u32) -> [u8; 4] {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255]
}

/// A picture `w` by `h` whose pixel at (x, y) is `colour(x, y)`.
fn picture(w: u32, h: u32, colour: impl Fn(u32, u32) -> u32) -> Vec<u8> {
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| rgba(colour(x, y))).collect()
}

/// What the scene paints at a world pixel: a sprite at (4, 4), 16 by 4, whose columns run
/// through the ramp two at a time, with a grey last column; a tile at (24, 0), 8 by 8, whose
/// rows run through it; and a strip of terrain along rows 24 to 27, a ramp colour by column.
fn painted(x: u32, y: u32) -> Option<u32> {
    match (x, y) {
        (4..20, 4..8) => Some(if x == 19 { GREY } else { RAMP[((x - 4) / 2 % 4) as usize] }),
        (24..32, 0..8) => Some(RAMP[(y / 2) as usize]),
        (_, 24..28) => Some(RAMP[(x % 4) as usize]),
        _ => None,
    }
}

struct Scene {
    h: Headless,
    sprite: Sprite,
}

fn scene() -> Scene {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.set_palette(Some(palette()));
    let sprite = h.renderer.add_sprite(16, 4, &picture(16, 4, |x, y| painted(x + 4, y + 4).unwrap()), None, (0, 0)).unwrap();
    let tile = h.renderer.add_sprite(8, 8, &picture(8, 8, |x, y| painted(x + 24, y).unwrap()), None, (0, 0)).unwrap();
    let mut cells = vec![0u32; 8 * 4];
    cells[3] = encode_cell(Some(tile), 0, false);
    h.world.add_tilemap(Vec2::ZERO, (8, 4), (8, 8), vec![LayerDesc { name: "tiles".into(), layer: 5, cells, ..Default::default() }], Vec::new());
    let t = h.world.create_terrain(W + 16, H + 16, Vec2::new(-8.0, -8.0), 1);
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32 - 8, y as i32 - 8);
        ((24..28).contains(&y) && x >= 0).then(|| (rgba(RAMP[(x % 4) as usize]), Material::Rock))
    });
    Scene { h, sprite }
}

/// The albedo at world tick `tick`, at 60 ticks a second, with `cycles`.
fn albedo(s: &mut Scene, cycles: &[Cycle], tick: u64) -> Image {
    s.h.renderer.settings.cycles = cycles.to_vec();
    s.h.renderer.set_time(tick, 0.0, 60.0);
    let mut f = s.h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    f.sprite(s.sprite, Vec2::new(4.0, 4.0)).layer(10);
    drop(f);
    s.h.render();
    s.h.renderer.read_buffer(BufferView::Albedo)
}

fn at(img: &Image, x: u32, y: u32) -> u32 {
    let i = ((y * img.0 + x) * 4) as usize;
    (img.2[i] as u32) << 16 | (img.2[i + 1] as u32) << 8 | img.2[i + 2] as u32
}

/// Every painted pixel shows the colour `step` entries along the ramp from its own; grey stays grey.
fn moved_by(img: &Image, step: i32) {
    for y in 0..H {
        for x in 0..W {
            let Some(own) = painted(x, y) else { continue };
            let want = match RAMP.iter().position(|&c| c == own) {
                Some(i) => RAMP[(i as i32 + step).rem_euclid(4) as usize],
                None => own,
            };
            assert_eq!(at(img, x, y), want, "pixel {x},{y} painted {own:06x}, {step} steps on");
        }
    }
}

#[test]
fn each_colour_of_the_ramp_moves_one_entry_along_in_sprites_tiles_and_terrain() {
    let mut s = scene();
    // Six entries a second at 60 ticks a second: a step every 10 ticks.
    let forward = [Cycle::new(0, 6.0)];
    let plain = albedo(&mut s, &[], 0);
    moved_by(&plain, 0);
    assert_eq!(albedo(&mut s, &forward, 0).2, plain.2, "at tick 0 nothing has moved");
    moved_by(&albedo(&mut s, &forward, 9), 0);
    let one = albedo(&mut s, &forward, 10);
    moved_by(&one, 1);
    moved_by(&albedo(&mut s, &forward, 25), 2);
    moved_by(&albedo(&mut s, &forward, 40), 0);
    moved_by(&albedo(&mut s, &[Cycle::new(0, 6.0).reversed()], 10), -1);
    // The second ramp is the greys: cycling it moves the sprite's grey column and nothing else.
    let greys = albedo(&mut s, &[Cycle::new(1, 6.0)], 10);
    assert_eq!(at(&greys, 19, 5), DARK);
    assert_eq!(at(&greys, 4, 5), RAMP[0]);
    // A ramp the palette does not have, and no palette at all, move nothing.
    assert_eq!(albedo(&mut s, &[Cycle::new(5, 6.0)], 10).2, plain.2);
    s.h.renderer.set_palette(None);
    assert_eq!(albedo(&mut s, &forward, 10).2, plain.2);
    std::fs::create_dir_all("target/shots/66").unwrap();
    save_png("target/shots/66/albedo_tick0.png", plain.0, plain.1, &plain.2).unwrap();
    save_png("target/shots/66/albedo_tick10.png", one.0, one.1, &one.2).unwrap();
}

#[test]
fn a_blended_cycle_dithers_between_the_colour_it_leaves_and_the_one_it_goes_to() {
    let mut s = scene();
    // Halfway between two steps: half of each 4 by 4 block of the world shows the next colour.
    let img = albedo(&mut s, &[Cycle::new(0, 6.0).blended()], 5);
    let (mut ahead, mut total) = (0, 0);
    for y in 24..28 {
        for x in 0..W {
            let own = RAMP.iter().position(|&c| Some(c) == painted(x, y)).unwrap();
            let shown = at(&img, x, y);
            assert!(shown == RAMP[own] || shown == RAMP[(own + 1) % 4], "pixel {x},{y} is {shown:06x}, off the two steps");
            ahead += (shown == RAMP[(own + 1) % 4]) as u32;
            total += 1;
        }
    }
    assert_eq!(ahead * 2, total, "{ahead} of {total} pixels are ahead");
    // Unblended, at the same moment, none are.
    moved_by(&albedo(&mut s, &[Cycle::new(0, 6.0)], 5), 0);
}

/// A dark cave: rock all round, a column of wall at x 36 to 40, and a glowing tile of the
/// ramp's brightest colour beside it, at (24, 8). Lit by global illumination alone.
fn cave() -> Headless {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.set_palette(Some(palette()));
    let s = &mut h.renderer.settings;
    s.lighting = true;
    s.ambient = Color::linear(0.01, 0.01, 0.01);
    s.gi = Gi::radiance_cascades();
    let glow = [128u8, 128, 255, 0].repeat(64);
    let tile = h.renderer.add_sprite(8, 8, &picture(8, 8, |_, _| RAMP[3]), Some(&glow), (0, 0)).unwrap();
    let mut cells = vec![0u32; 8 * 4];
    cells[8 + 3] = encode_cell(Some(tile), 0, false);
    h.world.add_tilemap(Vec2::ZERO, (8, 4), (8, 8), vec![LayerDesc { name: "lava".into(), layer: 5, cells, ..Default::default() }], Vec::new());
    let t = h.world.create_terrain(W + 16, H + 16, Vec2::new(-8.0, -8.0), 1);
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32 - 8, y as i32 - 8);
        ((36..40).contains(&x) || y >= 24).then_some((rgba(GREY), Material::Rock))
    });
    h
}

/// The light and global illumination buffers at world tick `tick`, after a few frames there,
/// for the light to settle.
fn light(h: &mut Headless, tick: u64) -> (Image, Image, Image) {
    h.renderer.settings.cycles = vec![Cycle::new(0, 6.0)];
    h.renderer.set_time(tick, 0.0, 60.0);
    for _ in 0..4 {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        drop(f);
        h.render();
    }
    (h.renderer.read_buffer(BufferView::Light), h.renderer.read_buffer(BufferView::Gi), h.renderer.read_final())
}

/// The summed red of the wall's face, x 36, rows 8 to 16.
fn on_wall(img: &Image) -> u32 {
    (8..16).map(|y| img.2[((y * img.0 + 36) * 4) as usize] as u32).sum()
}

#[test]
fn a_cycling_tile_that_glows_changes_the_light_on_the_wall_beside_it() {
    let mut h = cave();
    // At tick 0 the tile shows its own colour, the ramp's brightest; ten ticks on, the
    // darkest, and its glow falls with the colour's luminance.
    let (light_bright, gi_bright, bright) = light(&mut h, 0);
    let (light_dark, gi_dark, dark) = light(&mut h, 10);
    assert!(on_wall(&gi_bright) > on_wall(&gi_dark) + 40, "global illumination on the wall: {} bright, {} dark", on_wall(&gi_bright), on_wall(&gi_dark));
    assert!(on_wall(&light_bright) > on_wall(&light_dark) + 40, "light on the wall: {} bright, {} dark", on_wall(&light_bright), on_wall(&light_dark));
    // And back: the cycle comes round to the brightest at tick 40.
    let (_, gi_again, _) = light(&mut h, 40);
    assert_eq!(on_wall(&gi_again), on_wall(&gi_bright));
    std::fs::create_dir_all("target/shots/66").unwrap();
    for (name, img) in [("cave_bright", &bright), ("cave_dark", &dark), ("gi_bright", &gi_bright), ("gi_dark", &gi_dark)] {
        save_png(format!("target/shots/66/{name}.png"), img.0, img.1, &img.2).unwrap();
    }
}

/// A game that cycles the ramp over a sprite, and holds the world from tick 10 to tick 40.
#[derive(Clone)]
struct Held {
    sprite: Sprite,
}

impl Held {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.gfx.set_palette(Some(palette()));
        ctx.gfx.settings.cycles = vec![Cycle::new(0, 6.0)];
        let sprite = ctx.gfx.add_sprite(16, 4, &picture(16, 4, |x, y| painted(x + 4, y + 4).unwrap()), None, (0, 0)).unwrap();
        Held { sprite }
    }
}

impl Game for Held {
    fn update(&mut self, ctx: &mut Ctx) {
        match ctx.time.tick {
            10 => ctx.time.pause_world(true),
            40 => ctx.time.pause_world(false),
            _ => {}
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(self.sprite, Vec2::new(4.0, 4.0));
    }
}

#[test]
fn a_held_world_holds_the_cycle_still_and_a_restore_takes_it_back() {
    let mut cfg = Config::new("colour cycling");
    cfg.gfx = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Held::init).unwrap();
    let shot = |h: &mut HeadlessGame<Held>| {
        h.render();
        at(&h.engine.renderer.read_buffer(BufferView::Albedo), 4, 5)
    };
    for _ in 0..12 {
        h.step();
    }
    // Held in tick 10's update, after which that tick's world moved: 11 ticks, one step.
    assert_eq!(h.engine.time.world_ticks(), 11);
    let held = shot(&mut h);
    assert_eq!(held, RAMP[1]);
    let snapshot = h.engine.snapshot();
    for _ in 0..20 {
        h.step();
        assert_eq!(shot(&mut h), held, "the cycle stands still while the world is held, at tick {}", h.engine.time.tick);
    }
    for _ in 0..20 {
        h.step();
    }
    // Lifted in tick 40's update: from tick 41 on the world moves, 11 + 11 ticks by tick 52.
    assert_eq!(h.engine.time.world_ticks(), 22);
    assert_eq!(shot(&mut h), RAMP[2]);
    h.engine.restore(&snapshot).unwrap();
    assert_eq!(shot(&mut h), held, "a restore takes the cycle back");
}
