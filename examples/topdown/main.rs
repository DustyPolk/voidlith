//! A yard seen from above: the first program in the top-down view (`Config::view`, SPEC.md
//! sections 7 and 15.4). A walled yard with a pond, a drift of snow against the south wall
//! and two lantern posts. The player walks in eight directions on a y-sorted layer, so the
//! posts hide it when it goes behind them. Walls stop it on either axis and it slides along
//! them; it wades through the pond, more slowly, and through the snow.
//!
//! The actor is `Actor::at`, as a side-view game spawns one: seen from above nothing pulls
//! it south, and `Actor::height` is how deep its footprint is, not how tall its picture.
//! Seen from above the materials lie on the floor (SPEC 13.3): the pond and the
//! drift stay where they are made. The kerb round the pond is only how it looks.
//!
//!   W A S D   walk
//!   Esc       quit
//!
//! Run:             cargo run --release --example topdown
//! Headless stills: cargo run --release --example topdown -- --headless <dir>

use voidlith::gfx::LayerCfg;
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::View;
use voidlith::sim::actors::Facing;

pub const W: u32 = 320;
pub const H: u32 = 180;
/// Where the south faces of the north wall end and the other walls begin: the yard's floor
/// is the pixels between.
pub const YARD: (Vec2, Vec2) = (Vec2::new(10.0, 22.0), Vec2::new(310.0, 168.0));
/// The pond: the middle of its north bank, and how far it reaches east, west and south.
pub const POND: (Vec2, Vec2) = (Vec2::new(226.0, 50.0), Vec2::new(40.0, 34.0));
/// The drift: the foot of its peak on the south wall, half its width, and its height.
pub const DRIFT: (Vec2, f32, f32) = (Vec2::new(75.0, 168.0), 35.0, 24.0);
pub const GATE: Vec2 = Vec2::new(160.0, 164.0);
const POSTS: [Vec2; 2] = [Vec2::new(120.0, 96.0), Vec2::new(200.0, 108.0)];
const TERRAIN: u8 = 0;
const ACTORS: u8 = 20;
const SPEED: f32 = 1.2;
/// The player's picture: wider and much taller than its footprint.
const FIGURE: (u32, u32) = (10, 14);

/// A number from 0 to 255 for a pixel, the same on every run: the grain of stone and grass.
fn grain(x: u32, y: u32) -> u32 {
    (x.wrapping_mul(0x9e37_79b1) ^ y.wrapping_mul(0x85eb_ca6b)).wrapping_mul(0xc2b2_ae35) >> 24
}

fn shade(rgb: [u8; 3], by: i32) -> [u8; 4] {
    let c = |v: u8| (v as i32 + by).clamp(0, 255) as u8;
    [c(rgb[0]), c(rgb[1]), c(rgb[2]), 255]
}

/// What stands in the yard: its walls, the pond in its kerb, the drift and the feet of the posts.
fn yard(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let (p, g) = (Vec2::new(x as f32 + 0.5, y as f32 + 0.5), grain(x, y) as i32 / 32);
    let (lo, hi) = YARD;
    if p.x < lo.x || p.x > hi.x || p.y < lo.y || p.y > hi.y {
        // The north wall shows its face, in courses of stone, under its top.
        let face = p.y > 12.0 && p.y < lo.y && p.x > lo.x && p.x < hi.x;
        let joint = face && (y % 5 == 2 || (x + (y / 5) * 4) % 9 == 0);
        let gate = p.y > hi.y && (p.x - GATE.x).abs() < 9.0;
        let rgb = if gate { [0x7a, 0x52, 0x2e] } else if joint { [0x3c, 0x3f, 0x4a] } else if face { [0x5d, 0x61, 0x6e] } else { [0x8d, 0x91, 0x9c] };
        return Some((shade(rgb, g - 4), if gate { Material::Wood } else { Material::Rock }));
    }
    let (bank, reach) = POND;
    let from_bank = (p - bank) / reach;
    if p.y > bank.y && from_bank.length() < 1.0 {
        return Some((shade([0x35, 0x74, 0xc4], g - (from_bank.length() * 24.0) as i32), Material::Water));
    }
    if p.y > bank.y && ((p - bank) / (reach + Vec2::splat(4.0))).length() < 1.0 {
        return Some((shade([0xa4, 0xa8, 0xb0], g * 3 - 12), Material::Rock));
    }
    let (foot, half, height) = DRIFT;
    if (p.x - foot.x).abs() < half && foot.y - p.y < height * (1.0 - (p.x - foot.x).abs() / half) {
        return Some((shade([0xee, 0xf2, 0xf8], -g), Material::Snow));
    }
    POSTS.iter().any(|post| (p.x - post.x).abs() < 3.0 && p.y < post.y && p.y > post.y - 3.0).then_some(([0x4a, 0x34, 0x22, 255], Material::Wood))
}

/// The floor under it all: grass, and flagstones from the gate up the middle.
fn floor(x: u32, y: u32) -> Option<[u8; 3]> {
    let g = grain(x, y) as i32;
    let path = (x as f32 - GATE.x).abs() < 9.0 && y > 60;
    let [r, gr, b, _] = if path {
        let joint = y % 8 == 0 || (x + (y / 8) * 5) % 9 == 0;
        shade([0xb9, 0xae, 0x98], if joint { -34 } else { g / 24 - 5 })
    } else {
        shade([0x4f, 0x8a, 0x45], if g > 236 { 22 } else { g / 20 - 6 })
    };
    Some([r, gr, b])
}

/// The player's picture facing one way, on one foot or the other: a hooded figure whose
/// face shows where it looks, and is hidden when it looks north.
fn figure(facing: Facing, stride: bool) -> Vec<u8> {
    let (w, h) = (FIGURE.0 as i32, FIGURE.1 as i32);
    let mut px = vec![0u8; (w * h * 4) as usize];
    let mut put = |x: i32, y: i32, rgb: u32| {
        if (0..w).contains(&x) && (0..h).contains(&y) {
            px[((y * w + x) * 4) as usize..][..4].copy_from_slice(&[(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255]);
        }
    };
    let (outline, hood, cloak, fold, skin, eye, boot) = (0x2a1c24, 0xb0413e, 0x7c2f3a, 0x5c2230, 0xf0c8a0, 0x2a1c24, 0x3a2a22);
    for y in 0..12 {
        // The hood is six pixels wide, the cloak under it eight, both with the corners off.
        let inset = match y {
            0 | 5 => 3,
            1..5 => 2,
            6 | 11 => 2,
            _ => 1,
        };
        for x in inset..w - inset {
            let edge = x == inset || x == w - inset - 1 || y == 0 || y == 11;
            put(x, y, if edge { outline } else if y < 6 { hood } else if (x + y) % 5 == 0 { fold } else { cloak });
        }
    }
    for (x, tall) in [(2, !stride), (6, stride)] {
        for y in 12..if tall { 14 } else { 13 } {
            put(x, y, boot);
            put(x + 1, y, boot);
        }
    }
    let look = facing.step();
    if look.y >= 0 {
        // Looking south or sideways: a face, turned to the side it looks to.
        let (from, to) = match look.x {
            0 => (3, 7),
            1 => (5 - look.y, 8),
            _ => (2, 5 + look.y),
        };
        for x in from..to {
            for y in 2..5 {
                put(x, y, skin);
            }
        }
        for x in [from + (look.x > 0) as i32, to - 1 - (look.x < 0) as i32] {
            put(x, 3, eye);
        }
    } else if look.x != 0 {
        // Looking north and to a side: the edge of a cheek.
        let x = if look.x > 0 { 7 } else { 2 };
        put(x, 2, skin);
        put(x, 3, skin);
    }
    px
}

/// A lantern post: its foot is two pixels of terrain, the rest only a picture.
fn post() -> Vec<u8> {
    let rows = ["..yy..", ".yYYy.", ".yYYy.", "..yy..", "..ww..", "..ww..", "..ww..", "..wW..", "..ww..", "..ww..", "..wW..", "..ww..", "..ww..", "..wW..", "..ww..", "..ww..", ".wwWw.", ".wwww."];
    rows.iter()
        .flat_map(|row| row.bytes())
        .flat_map(|c| match c {
            b'y' => [0xd9, 0x9a, 0x2e, 255],
            b'Y' => [0xff, 0xe6, 0x8a, 255],
            b'w' => [0x6b, 0x48, 0x2c, 255],
            b'W' => [0x4a, 0x34, 0x22, 255],
            _ => [0; 4],
        })
        .collect()
}

#[derive(Clone)]
pub struct Yard {
    pub player: ActorId,
    /// One picture for each `Facing`, by its number, on each foot.
    figures: [[Sprite; 2]; 8],
    post: Sprite,
    /// What `draw` shows of the player: where it was and is, which way it faces, which foot.
    shown: (Vec2, Vec2, Facing, bool),
    walked: u32,
}

impl Yard {
    pub fn init(ctx: &mut Ctx) -> Yard {
        let s = &mut ctx.gfx.settings;
        s.lighting = true;
        s.ambient = Color::linear(0.55, 0.57, 0.62);
        // Seen from above a pond has no surface line for waves to run along.
        s.liquid_waves = 0.0;
        ctx.gfx.set_layer(ACTORS, LayerCfg { y_sort: true, ..Default::default() });
        let terrain = ctx.sim.world.create_terrain(W, H, Vec2::ZERO, TERRAIN);
        terrain.generate_materials(yard);
        terrain.generate_back(floor);
        ctx.input.bind_axis("move_x", Key::A, Key::D);
        ctx.input.bind_axis("move_y", Key::W, Key::S);

        let pivot = (FIGURE.0 as i32 / 2, FIGURE.1 as i32);
        let figures = Facing::ALL.map(|facing| [false, true].map(|stride| ctx.gfx.sprite_from_rgba(FIGURE.0, FIGURE.1, &figure(facing, stride), pivot)));
        let post = ctx.gfx.sprite_from_rgba(6, 18, &post(), (3, 18));
        // A footprint six pixels wide and four deep, at the feet of a picture fourteen tall.
        let player = ctx.actors.spawn(Actor { half_width: 3.0, height: 4.0, ..Actor::at(GATE) }).unwrap();
        ctx.actors.face(player, Facing::North);
        Yard { player, figures, post, shown: (GATE, GATE, Facing::North, false), walked: 0 }
    }
}

impl Game for Yard {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.input.key_pressed(Key::Escape) {
            ctx.time.quit();
        }
        let stick = Vec2::new(ctx.input.value("move_x"), ctx.input.value("move_y")).clamp_length_max(1.0);
        // The way it faces is kept from its last step: it stands looking where it walked.
        let facing = ctx.actors.facing(self.player).unwrap_or_default();
        let a = ctx.actors.get_mut(self.player).unwrap();
        a.vel = stick * SPEED; // the engine adds no gravity to it in this view
        self.walked = if stick == Vec2::ZERO { 0 } else { self.walked + 1 };
        self.shown = (a.prev, a.pos, facing, self.walked / 8 % 2 == 1);
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(W as f32, H as f32) * 0.5);
        for at in POSTS {
            frame.sprite(self.post, at).layer(ACTORS);
            frame.light(Light::point(at - Vec2::new(0.0, 16.0), 70.0).color(Color::hex(0xffd28a)).intensity(0.9));
        }
        let (prev, pos, facing, stride) = self.shown;
        frame.sprite(self.figures[facing as usize][stride as usize], prev.lerp(pos, frame.alpha())).layer(ACTORS);
    }
}

pub fn config() -> Config {
    Config::new("Yard").pixel_art(W, H).view(View::TopDown)
}

/// The game with no window, for the stills and the test.
pub fn headless() -> Result<HeadlessGame<Yard>, String> {
    HeadlessGame::new(&config(), 1, Yard::init)
}

/// A walk round the yard that takes every one of the eight directions, wades into the pond,
/// crosses the drift and meets all four walls: the keys held on each leg, and for how many ticks.
pub const ROUND: [(&[Key], u32); 14] = [
    (&[Key::W], 103),
    (&[Key::D], 55),
    (&[Key::S], 34),
    (&[Key::W], 40),
    (&[Key::A], 200),
    (&[Key::A, Key::S], 60),
    (&[Key::S, Key::D], 70),
    (&[Key::S], 30),
    (&[Key::D], 220),
    (&[Key::W, Key::A], 36),
    (&[Key::W], 100),
    (&[Key::W, Key::D], 20),
    (&[Key::A], 112),
    (&[Key::S], 56),
];

/// Walks `ROUND`, calling `after` with the number of each leg when it ends.
pub fn walk_round(h: &mut HeadlessGame<Yard>, mut each_tick: impl FnMut(&HeadlessGame<Yard>, usize), mut after: impl FnMut(&HeadlessGame<Yard>, usize)) {
    for (leg, (keys, ticks)) in ROUND.iter().enumerate() {
        for &key in *keys {
            h.engine.input.set_key(key, true);
        }
        for _ in 0..*ticks {
            h.step();
            each_tick(h, leg);
        }
        for &key in *keys {
            h.engine.input.set_key(key, false);
        }
        after(h, leg);
    }
}

fn stills(dir: &str) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
    let mut h = headless()?;
    let mut saved = Ok(());
    walk_round(&mut h, |_, _| {}, |h, leg| {
        let name = match leg {
            2 => "pond",
            5 => "west_wall",
            7 => "drift",
            13 => "yard",
            _ => return,
        };
        saved = saved.clone().and(h.save_final(format!("{dir}/{name}.png")));
    });
    saved
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result = match args.iter().position(|a| a == "--headless") {
        Some(i) => stills(args.get(i + 1).map_or("topdown-stills", String::as_str)),
        None => voidlith::run(config(), Yard::init),
    };
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
