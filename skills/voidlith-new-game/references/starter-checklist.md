# New-game starter checklist and templates

Reference templates for bootstrapping a standalone `voidlith` game project.

## Minimal `Cargo.toml`

```toml
[package]
name = "my-game"
version = "0.1.0"
edition = "2024"

[dependencies]
voidlith = { git = "https://github.com/DustyPolk/voidlith", default-features = false, features = ["game-2d"] }

[profile.dev]
opt-level = 1

[profile.dev.package."*"]
opt-level = 3
debug = "line-tables-only"

# Fast-compile dev profile; pair with `--features voidlith/dynamic-linking`:
#   cargo run --profile dev-fast --features voidlith/dynamic-linking
[profile.dev-fast]
inherits = "dev"
opt-level = 0
debug = "line-tables-only"

[profile.dev-fast.package."*"]
opt-level = 3
debug = "line-tables-only"

[profile.release]
lto = "thin"
```

### Feature add-on checklist

Add to `features = ["game-2d", ...]` only as needed:

| Need | Add feature(s) |
| --- | --- |
| Gameplay rewind / debug time controls | `"rewind"` (adds `Clone` bound on `Game`; implement field-wise `Clone::clone_from`) |
| `.vlbug` **Bug Report** capture & replay | `"bugs"` |
| Rolling clip recording | `"clips"` |
| World-only **Foresight** previews | `"foresight"` |
| Dynamic rain/snow/wind weather | `"sim-weather"` |
| Gamepad input | `"gamepad"` |
| Global illumination / water / fog / volumetrics / **Feedback** / custom shaders | `"gfx-gi"`, `"gfx-water"`, `"gfx-fog"`, `"gfx-volumetrics"`, `"gfx-feedback"`, `"gfx-custom-shaders"` |
| Hot-reloaded Luau entity behaviours | `"lua"` (adds C++ Luau build time) |

## Starter `Game` + two-tier tests

`voidlith new` writes these files. The game is a library (`src/lib.rs`) so the tests in `tests/` can build it; the binary's `main` only calls `voidlith::run`.

### Minimal `Game` (`src/lib.rs`)

```rust
use voidlith::prelude::*;
use voidlith::world::tilemap::{LayerDesc, encode_cell};

pub const FLOOR_TOP: f32 = 160.0;
pub const TILE: u32 = 16;
pub const FLOOR: [u8; 3] = [86, 125, 70];
const PLAYER: Vec2 = Vec2::splat(12.0);
const COIN: Vec2 = Vec2::splat(6.0);

#[derive(Clone)]
pub struct App {
    pub pos: Vec2,
    pub coin: Option<Vec2>,
    pub score: u32,
}

impl App {
    pub fn boot(ctx: &mut Ctx) -> Self {
        let tile = ctx.gfx.sprite_from_rgba(TILE, TILE, &[FLOOR[0], FLOOR[1], FLOOR[2], 255].repeat((TILE * TILE) as usize), (0, 0));
        let floor = vec![encode_cell(Some(tile), 0, true); 20];
        ctx.world.add_tilemap(Vec2::new(0.0, FLOOR_TOP), (20, 1), (TILE, TILE), vec![LayerDesc { name: "floor".into(), cells: floor, ..Default::default() }], Vec::new());
        Self { pos: Vec2::new(40.0, FLOOR_TOP - PLAYER.y), coin: Some(Vec2::new(120.0, FLOOR_TOP - COIN.y)), score: 0 }
    }

    pub fn config() -> Config {
        Config {
            gfx: GfxConfig::compact(),
            save_version: env!("CARGO_PKG_VERSION").into(),
            icon: Some("assets/icon.png".into()),
            ..Config::new("my-game")
        }
        .pixel_art(320, 180)
    }
}

fn overlap(a: Vec2, a_size: Vec2, b: Vec2, b_size: Vec2) -> bool {
    a.cmplt(b + b_size).all() && b.cmplt(a + a_size).all()
}

impl Game for App {
    fn update(&mut self, ctx: &mut Ctx) {
        let speed = 1.5;
        if ctx.input.key_down(Key::D) {
            self.pos.x += speed;
        }
        if ctx.input.key_down(Key::A) {
            self.pos.x -= speed;
        }
        if self.coin.is_some_and(|coin| overlap(self.pos, PLAYER, coin, COIN)) {
            self.coin = None;
            self.score += 1;
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(160.0, 90.0));
        frame.rect(self.pos, PLAYER, Color::rgb8(80, 160, 242));
        if let Some(coin) = self.coin {
            frame.rect(coin, COIN, Color::rgb8(242, 199, 64));
        }
    }
}
```

### Tier 1 gameplay tests with no GPU (`tests/smoke.rs`, run under `VOIDLITH_NO_GPU=1`)

```rust
use my_game::{App, FLOOR, FLOOR_TOP, TILE};
use voidlith::headless::{ColorBounds, HeadlessGame, PixelRect, assert_region_mean_color, skip_without_gpu};
use voidlith::prelude::*;

const OUTPUT_SCALE: u32 = 2;

fn config() -> Config {
    let mut cfg = App::config();
    cfg.gfx = GfxConfig::headless_test((320, 180));
    cfg
}

fn game_without_gpu() -> HeadlessGame<App> {
    HeadlessGame::without_gpu(&config(), OUTPUT_SCALE, App::boot).expect("the game boots with no GPU")
}

#[test]
fn walking_into_the_coin_scores() {
    let mut game = game_without_gpu();
    assert_eq!(game.engine.game.score, 0);

    game.hold_key(Key::D, 60);

    assert_eq!(game.engine.game.score, 1);
    assert!(game.engine.game.coin.is_none());
    game.engine.assert_no_errors().unwrap();
}

#[test]
fn the_same_keys_play_the_same_game() {
    let play = || {
        let mut game = game_without_gpu();
        game.hold_key(Key::D, 15);
        game.hold_key(Key::A, 5);
        (game.engine.game.pos, game.engine.game.score, game.engine.state_hash())
    };
    assert_eq!(play(), play());
}
```

### Tier 2 headless GPU test (`tests/smoke.rs`)

The region is the floor's tiles in **Player Output**. The test fails when they are not drawn, which `assert_not_blank` does not: the player's square alone makes the frame not blank.

```rust
#[test]
fn the_frame_shows_the_floor() {
    if skip_without_gpu() {
        return;
    }
    let mut game = HeadlessGame::new(&config(), OUTPUT_SCALE, App::boot).expect("a GPU (set VOIDLITH_NO_GPU=1 on a machine with none)");
    game.step_ticks(2);
    game.engine.assert_no_errors().unwrap();

    let (w, h, rgba) = game.read_output();
    let floor = PixelRect::new(0, FLOOR_TOP as u32 * OUTPUT_SCALE, w, TILE * OUTPUT_SCALE);
    let near = ColorBounds::rgb(FLOOR.map(|c| c - 4), FLOOR.map(|c| c + 4));
    assert_region_mean_color(w, h, &rgba, floor, near).expect("the floor's tiles are drawn");
}
```

## Bootstrap verification checklist

- [ ] `Cargo.toml` uses `default-features = false, features = ["game-2d"]` (plus only needed add-ons) and sets `[profile.dev]`, `[profile.dev.package."*"]`, and `[profile.release] lto = "thin"`.
- [ ] Portable skills are installed via `voidlith skills install` (for Gemini/Antigravity, Gemini CLI, and Claude Code) and `AGENTS.md`, `CLAUDE.md`, and `GEMINI.md` exist at repo root.
- [ ] `voidlith check` exits `0` on all assets.
- [ ] `VOIDLITH_NO_GPU=1 cargo test` exits `0`, and a `HeadlessGame::without_gpu` test covers each gameplay rule.
- [ ] `cargo test` on a machine with a GPU exits `0` and prints no `SKIPPED` line, with `Engine::assert_no_errors()` and a region assertion for each thing the frame must show.
