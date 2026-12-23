//! Scripted: a Tiled level with enemies written entirely in Lua.
//!
//!   A / D  walk     Space  jump     J  shock nearby enemies     F1  stats     F2  buffers     Esc  quit
//!   Gamepad: left stick or d-pad to walk, A to jump, X to shock. The prompt at the bottom
//!   names the keys or the pad's buttons, whichever was used last.
//!
//! The level is assets/level.tmj, the sprites are Aseprite files, and each creature's
//! behaviour is a script in assets/scripts, as are the lift's and the crusher's. Edit a
//! script, a sprite or the level while the game runs and it reloads.
//!
//! Run:                 cargo run --release --example scripted
//! With a script's material: SCRIPTED_GLOW=1 cargo run --release --example scripted
//!                       puts a crystal by the player whose colour and glow a script animates
//!                       through a WGSL material (assets/scripts/glow_material.luau).
//! Scripted, no window: cargo run --release --example scripted -- --headless <output directory>

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::gfx::particles::ParticleKind;
use voidlith::input::{InputDevice, PadAxis, PadButton};

const PALETTE: &[u32] = &[
    0x0b0d1a, 0x1b1f33, 0x2d3350, 0x495273, 0x6d7a99, 0x9aa7bf, 0xcdd6e3, 0xffffff, 0x1f1410, 0x3b2418, 0x5c3a22, 0x855a32,
    0xb0834a, 0xd9b877, 0x10291c, 0x1e4a2a, 0x2f7336, 0x58a23f, 0x9bd14f, 0x4a0f16, 0x8f1d1d, 0xd1401f, 0xf07b23, 0xf9b83a,
    0xfdf07a, 0x152a54, 0x24509a, 0x3a86d6, 0x6fc3f0, 0xb5ecf7, 0x2a1640, 0x5a2a73, 0x9b4bb0, 0xe08ad8,
];

#[derive(Clone)]
struct Torch {
    pos: Vec2,
    radius: f32,
    color: Color,
}

#[derive(Clone)]
struct Scripted {
    player: Option<ActorId>,
    torches: Vec<Torch>,
    cam: Vec2,
    prev_cam: Vec2,
    world: Vec2,
    enemies: usize,
    last_error: String,
    tick: u64,
}

impl Scripted {
    fn init(ctx: &mut Ctx) -> Self {
        // What the player does, by name, on the keyboard and on a pad. The player's script
        // asks for these, not for keys.
        ctx.input.bind_axis("move", Key::A, Key::D);
        ctx.input.bind_pad_axis("move", PadAxis::LeftX);
        ctx.input.bind_axis("move", PadButton::DPadLeft, PadButton::DPadRight);
        ctx.input.bind("jump", [Key::Space]);
        ctx.input.bind("jump", [PadButton::South]);
        ctx.input.bind("shock", [Key::J]);
        ctx.input.bind("shock", [PadButton::West]);
        let gfx = &mut *ctx.gfx;
        gfx.set_palette(Some(Palette::from_hex(PALETTE)));
        gfx.settings.lighting = true;
        gfx.settings.ambient = Color::linear(0.22, 0.24, 0.4);
        gfx.settings.light_bands = 5.0;
        gfx.settings.dither = 0.8;
        gfx.settings.bloom = 0.8;
        gfx.particles.set_kind(0, ParticleKind { layer: 110, ..Default::default() });
        gfx.particles.set_kind(1, ParticleKind { gravity: 0.04, bounce: 0.5, emissive: 1.0, fade_ticks: 20.0, layer: 111, ..Default::default() });

        // The level: three tile layers and one object layer.
        let map_index = ctx.assets.load_tiled(gfx, &mut ctx.sim.world, "assets/level.tmj", Vec2::ZERO, 10).expect("level");
        let map = &ctx.sim.world.tilemaps[map_index];
        let world = Vec2::new((map.size.0 * map.tile.0) as f32, (map.size.1 * map.tile.1) as f32);
        let objects = map.objects.clone();

        ctx.assets.load_sheet(gfx, "player", "assets/player.aseprite", Pivot::BottomCenter).expect("player sprite");
        ctx.assets.load_sheet(gfx, "slime", "assets/slime.aseprite", Pivot::At(8, 12)).expect("slime sprite");
        ctx.assets.load_sheet(gfx, "bat", "assets/bat.aseprite", Pivot::BottomCenter).expect("bat sprite");
        for name in ["player", "slime", "bat", "lift", "crusher"] {
            ctx.scripts.load_file(name, format!("assets/scripts/{name}.luau")).expect("behaviour script");
        }
        ctx.hot_reload.enabled = true;
        ctx.spawn_solids_from_map(map_index);

        // Objects in the map decide what spawns where.
        let (mut player, mut torches) = (None, Vec::new());
        for o in &objects {
            let feet = o.pos + Vec2::new(o.size.x * 0.5, o.size.y);
            match o.class.as_str() {
                "torch" => {
                    let hex = o.text("color").and_then(|c| u32::from_str_radix(c, 16).ok()).unwrap_or(0xffffff);
                    torches.push(Torch { pos: o.center(), radius: o.number("radius", 60.0) as f32, color: Color::hex(hex) });
                }
                class => {
                    let Some(sheet) = ctx.assets.find(class) else { continue };
                    let actor = Actor { sheet: Some(sheet), anim: ctx.assets.sheet(sheet).all(), ..Actor::at(feet) };
                    let id = ctx.spawn_scripted(class, actor);
                    if class == "player" {
                        player = id;
                    }
                }
            }
        }
        if std::env::var_os("SCRIPTED_GLOW").is_some()
            && let (Some(sheet), Some(near)) = (ctx.assets.find("slime"), player.and_then(|id| ctx.actors.get(id)).map(|p| p.pos))
        {
            ctx.scripts.load_file("glow_material", "assets/scripts/glow_material.luau").expect("glow script");
            let crystal = Actor { sheet: Some(sheet), anim: ctx.assets.sheet(sheet).all(), ..Actor::at(near + Vec2::new(28.0, 0.0)) };
            ctx.spawn_scripted("glow_material", crystal);
        }
        let cam = Vec2::new(160.0, 90.0);
        Scripted { player, torches, cam, prev_cam: cam, world, enemies: 0, last_error: String::new(), tick: 0 }
    }
}

impl Game for Scripted {

    fn update(&mut self, ctx: &mut Ctx) {
        self.tick = ctx.time.tick;
        if ctx.input.key_pressed(Key::Escape) {
            ctx.time.quit();
        }
        if ctx.input.key_pressed(Key::F1) {
            ctx.gfx.settings.show_stats = !ctx.gfx.settings.show_stats;
        }
        if ctx.input.key_pressed(Key::F2) {
            ctx.gfx.settings.buffer_view = ctx.gfx.settings.buffer_view.next();
        }
        let enemy = ctx.actors.tag("enemy");
        self.enemies = ctx.actors.iter().filter(|(_, a)| a.tags & enemy != 0).count();
        if let Some(e) = ctx.scripts.take_errors().pop() {
            self.last_error = e;
        }

        self.prev_cam = self.cam;
        if let Some(p) = self.player.and_then(|id| ctx.actors.get(id)) {
            self.cam += (p.pos + Vec2::new(0.0, -20.0) - self.cam) * 0.1;
        }
        let half = ctx.gfx.virtual_size() * 0.5;
        self.cam = self.cam.clamp(half, self.world - half);
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(self.prev_cam.lerp(self.cam, frame.alpha()));
        let time = self.tick as f32 / 60.0;
        for t in &self.torches {
            let flicker = 1.0 + 0.08 * (time * 11.0 + t.pos.x).sin();
            frame.light(Light::point(t.pos, t.radius + 20.0).color(t.color).intensity(1.5 * flicker));
        }
        use std::fmt::Write;
        let mut line = voidlith::gfx::frame::StackStr::<64>::new();
        let _ = write!(line, "ENEMIES {}", self.enemies);
        frame.ui_text(Vec2::new(3.0, 3.0), line.as_str(), Color::hex(0xcdd6e3));
        // The debug keys have no buttons on a pad, so a pad player is not shown them.
        let input = frame.input();
        let mut keys = input.hint("{move} MOVE  {jump} JUMP  {shock} SHOCK");
        if input.device() == InputDevice::Keyboard {
            keys.push_str("  F1 STATS  F2 BUFFERS  ESC QUIT");
        }
        frame.ui_text(Vec2::new(3.0, 173.0), &keys, Color::hex(0x6d7a99));
        if !self.last_error.is_empty() {
            let shown = &self.last_error[..self.last_error.len().min(78)];
            frame.ui_text(Vec2::new(3.0, 10.0), shown, Color::hex(0xd1401f));
        }
    }
}

/// Plays a fixed script with no window and saves screenshots, for automated checks.
fn run_headless(dir: &str) -> Result<(), String> {
    let mut h = HeadlessGame::new(&Config::new("Scripted").pixel_art(320, 180), 4, Scripted::init)?;
    h.engine.renderer.settings.gpu_timings = true;
    let shots = [(30, "01_start"), (150, "02_walk"), (242, "03_shock"), (420, "04_later")];
    let start = h.engine.game.player.and_then(|id| h.engine.actors.get(id)).map(|p| p.pos).ok_or("no player spawned")?;
    h.step();
    println!("scripted: {} scripted actors, {} enemies at start", h.engine.scripts.scripted_actors(), h.engine.game.enemies);
    for t in 0..=420u32 {
        let input = &mut h.engine.input;
        // Walk right, hopping over crates and pits, and shock whatever comes close.
        match t {
            40 => input.set_key(Key::D, true),
            330 => input.set_key(Key::D, false),
            _ => {}
        }
        if t >= 70 && t % 40 == 30 {
            input.set_key(Key::Space, true);
        } else if t % 40 == 32 {
            input.set_key(Key::Space, false);
        }
        if t >= 150 && t % 16 == 0 {
            input.set_key(Key::J, true);
        } else if t % 16 == 2 {
            input.set_key(Key::J, false);
        }
        h.step();
        if let Some((_, name)) = shots.iter().find(|(tick, _)| *tick == t) {
            h.save_output(format!("{dir}/scripted_{name}.png"))?;
        }
    }
    let end = h.engine.game.player.and_then(|id| h.engine.actors.get(id)).map(|p| p.pos).ok_or("the player is gone")?;
    println!("scripted: player walked from x={:.0} to x={:.0}; {} enemies left", start.x, end.x, h.engine.game.enemies);
    println!("scripted: script errors: {:?}", h.engine.game.last_error);
    h.engine.renderer.flush_gpu_times();
    println!("adapter: {}", h.engine.renderer.gpu.info.name);
    print!("{}", h.engine.renderer.gpu_times);
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result = match args.iter().position(|a| a == "--headless") {
        Some(i) => run_headless(args.get(i + 1).map_or(".", String::as_str)),
        None => voidlith::run(Config::new("Scripted").pixel_art(320, 180), Scripted::init),
    };
    if let Err(e) = result {
        eprintln!("scripted failed: {e}");
        std::process::exit(1);
    }
}
