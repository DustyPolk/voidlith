//! HeadlessGame integration tests for the immediate-mode Menu Kit (ADR-0016):
//! 1. Multi-input parity: identical outcomes driving the same multi-control menu via keyboard
//!    frames, gamepad frames, and mouse frames separately (buttons, toggles, sliders, choices,
//!    lists, key-capture rows with conflict/swap + inline button hints, and text fields).
//! 2. Custom `UiStyle` overrides (9-slice panel, font, spacing, colors) rendered cleanly within
//!    hardware **UI Clip** bounds on the integer pixel grid (Rule R3).
//! 3. Direct immediate-mode `Frame::menu_column_mut` / `Frame::menu_row_mut` usage.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voidlith::assets::Rect;
use voidlith::gfx::menu::{
    KeyCaptureOutcome, Menu, MenuState, UiStyle,
};
use voidlith::gfx::panel::Panel;
use voidlith::headless::{HeadlessGame, skip_without_gpu};
use voidlith::input::{Button, Key, MouseButton, PadAxis, PadButton, PadFamily, TextField};
use voidlith::prelude::*;

const W: u32 = 240;
const H: u32 = 180;
const MENU_RECT: Rect = Rect { x: 20, y: 12, w: 200, h: 156 };
const DIFFS: &[&str] = &["EASY", "NORMAL", "HARD"];
const SLOTS: &[&str] = &["SLOT 1", "SLOT 2", "SLOT 3", "SLOT 4"];

fn unique_temp_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voidlith-menu-{tag}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        Self(unique_temp_dir(tag))
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Debug, PartialEq)]
struct OutcomeSnapshot {
    play_clicks: u32,
    vsync: bool,
    volume: f32,
    difficulty: usize,
    slot: usize,
    slot_activated: Option<usize>,
    name: String,
    name_submitted: bool,
    saw_conflict: bool,
    jump_slot0: Option<Button>,
    dig_slot0: Option<Button>,
    back_count: u32,
}

#[derive(Clone)]
struct MenuParityGame {
    style: UiStyle,
    menu: MenuState,
    play_clicks: u32,
    vsync: bool,
    volume: f32,
    difficulty: usize,
    slot: usize,
    slot_activated: Option<usize>,
    name: TextField,
    name_submitted: bool,
    saw_conflict: bool,
    back_count: u32,
}

impl MenuParityGame {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.input.bind("jump", [Button::Key(Key::Space), Button::Pad(PadButton::South)]);
        ctx.input.bind("dig", [Button::Key(Key::J), Button::Pad(PadButton::West)]);
        let mut name = TextField::with_max_chars(16);
        name.set_text("P1");
        Self {
            style: UiStyle::default(),
            menu: MenuState::new(),
            play_clicks: 0,
            vsync: false,
            volume: 0.5,
            difficulty: 0,
            slot: 0,
            slot_activated: None,
            name,
            name_submitted: false,
            saw_conflict: false,
            back_count: 0,
        }
    }

    fn snapshot(&self, input: &Input) -> OutcomeSnapshot {
        OutcomeSnapshot {
            play_clicks: self.play_clicks,
            vsync: self.vsync,
            volume: self.volume,
            difficulty: self.difficulty,
            slot: self.slot,
            slot_activated: self.slot_activated,
            name: self.name.text().to_string(),
            name_submitted: self.name_submitted,
            saw_conflict: self.saw_conflict,
            jump_slot0: input.binding_slot("jump", 0),
            dig_slot0: input.binding_slot("dig", 0),
            back_count: self.back_count,
        }
    }
}

impl Game for MenuParityGame {
    fn update(&mut self, ctx: &mut Ctx) {
        let (jump_out, dig_out) = {
            let mut m = Menu::column(MENU_RECT, &self.style, &mut self.menu, ctx.input);
            if m.button("PLAY") {
                self.play_clicks += 1;
            }
            m.toggle("VSYNC", &mut self.vsync);
            m.slider("MUSIC", &mut self.volume, 0.0, 1.0, 0.25);
            m.choice("DIFF", DIFFS, &mut self.difficulty);
            let list_res = m.list("SAVES", SLOTS, 2, &mut self.slot);
            if list_res.activated {
                self.slot_activated = Some(self.slot);
            }
            let jump_out = m.key_capture("JUMP", "jump", 0);
            let dig_out = m.key_capture("DIG", "dig", 0);
            let tf_res = m.text_field("NAME", &mut self.name);
            if tf_res.submitted {
                self.name_submitted = true;
            }
            if m.back_pressed() {
                self.back_count += 1;
            }
            (jump_out, dig_out)
        };
        if matches!(jump_out, KeyCaptureOutcome::Conflict(_)) || matches!(dig_out, KeyCaptureOutcome::Conflict(_)) {
            self.saw_conflict = true;
        }
        ctx.persist_rebind("jump", &jump_out);
        ctx.persist_rebind("dig", &dig_out);
    }

    fn draw(&self, frame: &mut Frame) {
        let mut m = frame.menu_column(MENU_RECT, &self.style, &self.menu);
        m.button("PLAY");
        m.toggle("VSYNC", self.vsync);
        m.slider("MUSIC", self.volume, 0.0, 1.0);
        m.choice("DIFF", DIFFS, self.difficulty);
        m.list("SAVES", SLOTS, 2, self.slot);
        m.key_capture("JUMP", "jump", 0);
        m.key_capture("DIG", "dig", 0);
        m.text_field("NAME", &self.name);
    }
}

fn rect_center(r: Rect) -> Vec2 {
    Vec2::new(r.x as f32 + r.w as f32 * 0.5, r.y as f32 + r.h as f32 * 0.5)
}

fn tap_pad_game<G: Game>(h: &mut HeadlessGame<G>, btn: PadButton) {
    h.engine.input.set_pad_button(btn, true);
    h.step();
    h.engine.input.set_pad_button(btn, false);
    h.step();
}

fn tap_key_game<G: Game>(h: &mut HeadlessGame<G>, key: Key) {
    h.tap_key(key);
    h.step();
}

#[test]
fn headless_game_multi_control_menu_parity_across_keyboard_gamepad_and_mouse() {
    let dir_kb = TempDir::new("kb");
    let dir_pad = TempDir::new("pad");
    let dir_mouse = TempDir::new("mouse");

    let make_cfg = |dir: &std::path::Path| {
        let mut cfg = Config::new("menu-parity").user_dir(dir);
        cfg.gfx = GfxConfig::headless_test((W, H));
        cfg.gfx.settings = Settings::pixel_art();
        cfg.audio = false;
        cfg
    };

    // --- 1. Keyboard mode ---
    let kb_snap = {
        let cfg = make_cfg(dir_kb.path());
        let mut h = HeadlessGame::without_gpu(&cfg, 2, MenuParityGame::init).unwrap();
        h.step();

        // 0: PLAY
        tap_key_game(&mut h, Key::Enter);
        // 1: VSYNC
        tap_key_game(&mut h, Key::Down);
        tap_key_game(&mut h, Key::Enter);
        // 2: MUSIC (+0.25 => 0.75)
        tap_key_game(&mut h, Key::Down);
        tap_key_game(&mut h, Key::Right);
        // 3: DIFF (0 -> 2)
        tap_key_game(&mut h, Key::Down);
        tap_key_game(&mut h, Key::Right);
        tap_key_game(&mut h, Key::Right);
        // 4: SAVES (scroll to slot 3 and activate, then leave list)
        tap_key_game(&mut h, Key::Down);
        tap_key_game(&mut h, Key::Down);
        tap_key_game(&mut h, Key::Down);
        tap_key_game(&mut h, Key::Down);
        tap_key_game(&mut h, Key::Enter);
        tap_key_game(&mut h, Key::Down);
        // 5: JUMP -> capture Key::K (clean rebind)
        tap_key_game(&mut h, Key::Enter);
        tap_key_game(&mut h, Key::K);
        // 6: DIG -> capture Key::K (conflict with JUMP) -> accept Swap
        tap_key_game(&mut h, Key::Down);
        tap_key_game(&mut h, Key::Enter);
        tap_key_game(&mut h, Key::K);
        tap_key_game(&mut h, Key::Enter);
        // 7: NAME -> edit, type "_OK", submit
        tap_key_game(&mut h, Key::Down);
        tap_key_game(&mut h, Key::Enter);
        h.engine.input.type_text("_OK");
        h.step();
        tap_key_game(&mut h, Key::Enter);
        // Back
        tap_key_game(&mut h, Key::Escape);

        assert!(h.engine.assert_no_errors().is_ok());
        h.engine.game.snapshot(&h.engine.input)
    };

    assert_eq!(kb_snap.play_clicks, 1);
    assert!(kb_snap.vsync);
    assert_eq!(kb_snap.volume, 0.75);
    assert_eq!(kb_snap.difficulty, 2);
    assert_eq!(kb_snap.slot, 3);
    assert_eq!(kb_snap.slot_activated, Some(3));
    assert_eq!(kb_snap.name, "P1_OK");
    assert!(kb_snap.name_submitted);
    assert!(kb_snap.saw_conflict);
    assert_eq!(kb_snap.jump_slot0, Some(Button::Key(Key::J)));
    assert_eq!(kb_snap.dig_slot0, Some(Button::Key(Key::K)));
    assert_eq!(kb_snap.back_count, 1);

    // --- 2. Gamepad mode ---
    let pad_snap = {
        let cfg = make_cfg(dir_pad.path());
        let mut h = HeadlessGame::without_gpu(&cfg, 2, MenuParityGame::init).unwrap();
        h.engine.input.set_pad_family(0, PadFamily::PlayStation);
        h.step();

        // 0: PLAY
        tap_pad_game(&mut h, PadButton::South);
        // 1: VSYNC via left stick down + South
        h.engine.input.set_pad_axis(PadAxis::LeftY, 0.9);
        h.step();
        h.engine.input.set_pad_axis(PadAxis::LeftY, 0.0);
        h.step();
        tap_pad_game(&mut h, PadButton::South);
        // 2: MUSIC via DPadDown + DPadRight
        tap_pad_game(&mut h, PadButton::DPadDown);
        tap_pad_game(&mut h, PadButton::DPadRight);
        // 3: DIFF via DPadDown + DPadRight x2
        tap_pad_game(&mut h, PadButton::DPadDown);
        tap_pad_game(&mut h, PadButton::DPadRight);
        tap_pad_game(&mut h, PadButton::DPadRight);
        // 4: SAVES -> DPadDown to list, DPadDown x3 to slot 3, South to activate, DPadDown out
        tap_pad_game(&mut h, PadButton::DPadDown);
        tap_pad_game(&mut h, PadButton::DPadDown);
        tap_pad_game(&mut h, PadButton::DPadDown);
        tap_pad_game(&mut h, PadButton::DPadDown);
        tap_pad_game(&mut h, PadButton::South);
        tap_pad_game(&mut h, PadButton::DPadDown);
        // 5: JUMP -> South to arm, capture Key::K
        tap_pad_game(&mut h, PadButton::South);
        tap_key_game(&mut h, Key::K);
        // 6: DIG -> DPadDown, South to arm, capture Key::K -> conflict -> South confirms Swap
        tap_pad_game(&mut h, PadButton::DPadDown);
        tap_pad_game(&mut h, PadButton::South);
        tap_key_game(&mut h, Key::K);
        tap_pad_game(&mut h, PadButton::South);
        // 7: NAME -> DPadDown, South to edit, type "_OK", South submits
        tap_pad_game(&mut h, PadButton::DPadDown);
        tap_pad_game(&mut h, PadButton::South);
        h.engine.input.type_text("_OK");
        h.step();
        tap_pad_game(&mut h, PadButton::South);
        // Back via East
        tap_pad_game(&mut h, PadButton::East);

        assert!(h.engine.assert_no_errors().is_ok());
        h.engine.game.snapshot(&h.engine.input)
    };

    assert_eq!(pad_snap, kb_snap, "gamepad menu outcome must match keyboard outcome identically");

    // --- 3. Mouse mode (at 2x window scale to verify window_to_screen mapping too!) ---
    let mouse_snap = {
        let cfg = make_cfg(dir_mouse.path());
        let scale = 2.0f32;
        let mut h = HeadlessGame::without_gpu(&cfg, scale as u32, MenuParityGame::init).unwrap();
        h.step();

        let click_virt = |h: &mut HeadlessGame<MenuParityGame>, v: Vec2| {
            h.click_mouse(v * scale, MouseButton::Left);
            h.step();
        };
        let style = h.engine.game.style;

        // 0: PLAY
        let r0 = h.engine.game.menu.item_rect(0).unwrap();
        click_virt(&mut h, rect_center(r0));
        // 1: VSYNC
        let r1 = h.engine.game.menu.item_rect(1).unwrap();
        click_virt(&mut h, rect_center(r1));
        // 2: MUSIC (75% on slider track)
        let r2 = h.engine.game.menu.item_rect(2).unwrap();
        let track = style.slider_track_rect(r2);
        click_virt(&mut h, Vec2::new(track.x as f32 + track.w as f32 * 0.75, track.y as f32 + track.h as f32 * 0.5));
        // 3: DIFF (click right side twice)
        let r3 = h.engine.game.menu.item_rect(3).unwrap();
        let right_pt = Vec2::new(r3.x as f32 + r3.w as f32 - 4.0, r3.y as f32 + r3.h as f32 * 0.5);
        click_virt(&mut h, right_pt);
        click_virt(&mut h, right_pt);
        // 4: SAVES (scroll down twice, click second visible row = slot 3)
        let r4 = h.engine.game.menu.item_rect(4).unwrap();
        let down_btn = style.list_scroll_down_rect(r4, true);
        click_virt(&mut h, rect_center(down_btn));
        click_virt(&mut h, rect_center(down_btn));
        let vis_row1 = style.list_row_rect(r4, true, 1);
        click_virt(&mut h, rect_center(vis_row1));
        // 5: JUMP -> click to arm, capture Key::K
        let r5 = h.engine.game.menu.item_rect(5).unwrap();
        click_virt(&mut h, rect_center(r5));
        tap_key_game(&mut h, Key::K);
        // 6: DIG -> click to arm, capture Key::K -> conflict -> click [SWAP]
        let r6 = h.engine.game.menu.item_rect(6).unwrap();
        click_virt(&mut h, rect_center(r6));
        tap_key_game(&mut h, Key::K);
        let swap_rect = style.conflict_swap_rect(r6);
        click_virt(&mut h, rect_center(swap_rect));
        // 7: NAME -> click to edit, type "_OK", click outside to submit
        let r7 = h.engine.game.menu.item_rect(7).unwrap();
        click_virt(&mut h, rect_center(r7));
        h.engine.input.type_text("_OK");
        h.step();
        click_virt(&mut h, Vec2::new(4.0, 4.0));
        // Back
        tap_key_game(&mut h, Key::Escape);

        assert!(h.engine.assert_no_errors().is_ok());
        h.engine.game.snapshot(&h.engine.input)
    };

    assert_eq!(mouse_snap, kb_snap, "mouse menu outcome must match keyboard outcome identically");

    // Verify Player Prefs persisted the swapped bindings across a fresh engine boot.
    let cfg_reloaded = make_cfg(dir_mouse.path());
    let reloaded = HeadlessGame::without_gpu(&cfg_reloaded, 1, MenuParityGame::init).unwrap();
    assert_eq!(reloaded.engine.input.binding_slot("jump", 0), Some(Button::Key(Key::J)));
    assert_eq!(reloaded.engine.input.binding_slot("dig", 0), Some(Button::Key(Key::K)));
}

fn make_test_panel(gfx: &mut Renderer, border_rgb: [u8; 3], fill_rgb: [u8; 3]) -> Panel {
    let mut grid = [0u8; 9 * 9 * 4];
    for y in 0..9u32 {
        for x in 0..9u32 {
            let is_border = x == 0 || y == 0 || x == 8 || y == 8;
            let c = if is_border { border_rgb } else { fill_rgb };
            let i = ((y * 9 + x) * 4) as usize;
            grid[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    let slice = |gfx: &mut Renderer, sx: u32, sy: u32| -> Sprite {
        let mut px = [0u8; 3 * 3 * 4];
        for y in 0..3u32 {
            for x in 0..3u32 {
                let src = (((sy + y) * 9 + (sx + x)) * 4) as usize;
                let dst = ((y * 3 + x) * 4) as usize;
                px[dst..dst + 4].copy_from_slice(&grid[src..src + 4]);
            }
        }
        gfx.add_sprite(3, 3, &px, None, (0, 0)).unwrap()
    };
    Panel {
        pieces: [
            slice(gfx, 0, 0),
            slice(gfx, 3, 0),
            slice(gfx, 6, 0),
            slice(gfx, 0, 3),
            slice(gfx, 3, 3),
            slice(gfx, 6, 3),
            slice(gfx, 0, 6),
            slice(gfx, 3, 6),
            slice(gfx, 6, 6),
        ],
        columns: [3, 3, 3],
        rows: [3, 3, 3],
    }
}

#[derive(Clone)]
struct CustomSkinGame {
    style: UiStyle,
    menu: MenuState,
    name: TextField,
    volume: f32,
    slot: usize,
}

impl Game for CustomSkinGame {
    fn update(&mut self, ctx: &mut Ctx) {
        let mut m = Menu::column(Rect { x: 24, y: 16, w: 120, h: 96 }, &self.style, &mut self.menu, ctx.input);
        m.heading("{color:#ffd040}CUSTOM SKIN{/}");
        let _ = m.button("A VERY LONG BUTTON LABEL THAT WOULD OVERFLOW WITHOUT UI CLIP");
        let _ = m.slider("VOL", &mut self.volume, 0.0, 1.0, 0.1);
        let _ = m.list("LIST", &["OVERFLOWING ROW ONE TWO THREE FOUR FIVE", "ROW TWO", "ROW THREE"], 2, &mut self.slot);
        let _ = m.text_field("NAME", &mut self.name);
    }

    fn draw(&self, frame: &mut Frame) {
        let mut m = frame.menu_column(Rect { x: 24, y: 16, w: 120, h: 96 }, &self.style, &self.menu);
        m.heading("{color:#ffd040}CUSTOM SKIN{/}");
        m.button("A VERY LONG BUTTON LABEL THAT WOULD OVERFLOW WITHOUT UI CLIP");
        m.slider("VOL", self.volume, 0.0, 1.0);
        m.list("LIST", &["OVERFLOWING ROW ONE TWO THREE FOUR FIVE", "ROW TWO", "ROW THREE"], 2, self.slot);
        m.text_field("NAME", &self.name);
    }
}

#[test]
fn custom_ui_style_renders_nine_slice_within_ui_clip_on_pixel_grid() {
    if skip_without_gpu() {
        return;
    }

    let mut cfg = Config::new("menu-skin");
    cfg.gfx = GfxConfig::headless_test((180, 140));
    cfg.gfx.settings = Settings::pixel_art();
    cfg.gfx.settings.sky_top = Color::BLACK;
    cfg.gfx.settings.sky_bottom = Color::BLACK;
    cfg.audio = false;

    let mut h = HeadlessGame::new(&cfg, 1, |ctx| {
        let panel = make_test_panel(ctx.gfx, [220, 60, 40], [20, 32, 56]);
        let font = ctx.gfx.small_font();
        let style = UiStyle::default()
            .panel(panel)
            .font(font)
            .padding(5)
            .spacing(3)
            .row_height(14)
            .accent(Color::rgb8(60, 220, 140));
        let mut name = TextField::new();
        name.set_text("WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW");
        CustomSkinGame { style, menu: MenuState::new(), name, volume: 0.6, slot: 0 }
    })
    .unwrap();

    // Also test IME composing display without crashing or leaking outside clip bounds.
    h.engine.input.set_composing("IME_PREEDIT", Some((0, 11)));
    h.step();
    assert!(h.engine.assert_no_errors().is_ok());

    let (w, h_px, rgba) = h.read_output();
    assert_eq!((w, h_px), (180, 140));

    let pixel = |x: u32, y: u32| -> [u8; 3] {
        let i = ((y * w + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };

    // Custom 9-slice border sits cleanly at the container edges (24..144, 16..112).
    let border_px = pixel(24, 16);
    assert!(border_px[0] > 180 && border_px[1] < 90 && border_px[2] < 80, "expected custom red 9-slice border at (24,16), got {border_px:?}");

    // Every pixel strictly outside the container rect [24..144, 16..112] must remain pure black
    // (confirming UI Clip prevented overflowing labels, lists, and text fields from spilling out).
    for y in 0..h_px {
        for x in 0..w {
            let inside = (24..144).contains(&x) && (16..112).contains(&y);
            if !inside {
                assert_eq!(
                    pixel(x, y),
                    [0, 0, 0],
                    "pixel at ({x}, {y}) outside menu UI Clip rect [24..144, 16..112] was overwritten: {:?}",
                    pixel(x, y)
                );
            }
        }
    }

    // Verify all recorded overlay sprite coordinates lie on the integer pixel grid (Rule R3).
    // Re-record one frame directly to inspect FrameData::overlay positions.
    {
        let mut frame = h.engine.renderer.begin_frame().with_input(&h.engine.input);
        h.engine.game.draw(&mut frame);
        assert!(!frame.d.overlay.is_empty());
        for inst in &frame.d.overlay {
            assert_eq!(inst.pos[0].fract(), 0.0, "overlay sprite x {} is not pixel-grid aligned", inst.pos[0]);
            assert_eq!(inst.pos[1].fract(), 0.0, "overlay sprite y {} is not pixel-grid aligned", inst.pos[1]);
        }
    }
}

#[test]
fn single_pass_frame_menu_column_mut_drives_and_draws_controls() {
    let mut cfg = Config::new("menu-frame-mut");
    cfg.gfx = GfxConfig::headless_test((200, 120));
    cfg.audio = false;

    #[derive(Clone)]
    struct Empty;
    impl Game for Empty {
        fn update(&mut self, _ctx: &mut Ctx) {}
        fn draw(&self, _frame: &mut Frame) {}
    }

    let mut h = HeadlessGame::without_gpu(&cfg, 1, |_| Empty).unwrap();
    let style = UiStyle::default();
    let mut state = MenuState::new();
    let mut pressed_btn = false;
    let mut flag = false;
    let mut vol = 0.5f32;
    let mut choice = 0usize;
    let mut input = Input::default();
    input.bind("jump", [Key::Space]);

    // First frame: focus on button 0, press Enter -> button activates.
    input.set_key(Key::Enter, true);
    input.begin_tick();
    {
        let mut frame = h.engine.renderer.begin_frame();
        let mut m = frame.menu_column_with_input(Rect { x: 8, y: 8, w: 180, h: 100 }, &style, &mut state, &mut input);
        if m.button("GO") {
            pressed_btn = true;
        }
        m.toggle("FLAG", &mut flag);
        m.slider("VOL", &mut vol, 0.0, 1.0, 0.25);
        m.choice("MODE", &["A", "B"], &mut choice);
        let _ = m.key_capture("JUMP", "jump", 0);
    }
    input.set_key(Key::Enter, false);
    assert!(pressed_btn);

    // Move down to toggle and flip it via menu_column_mut (using frame.with_input(&input)).
    input.set_key(Key::Down, true);
    input.begin_tick();
    {
        let mut frame = h.engine.renderer.begin_frame().with_input(&input);
        let mut m = frame.menu_column_mut(Rect { x: 8, y: 8, w: 180, h: 100 }, &style, &mut state);
        let _ = m.button("GO");
        m.toggle("FLAG", &mut flag);
        m.slider("VOL", &mut vol, 0.0, 1.0, 0.25);
        m.choice("MODE", &["A", "B"], &mut choice);
    }
    input.set_key(Key::Down, false);
    assert_eq!(state.focus(), 1);

    input.set_key(Key::Enter, true);
    input.begin_tick();
    {
        let mut frame = h.engine.renderer.begin_frame().with_input(&input);
        let mut m = frame.menu_column_mut(Rect { x: 8, y: 8, w: 180, h: 100 }, &style, &mut state);
        let _ = m.button("GO");
        m.toggle("FLAG", &mut flag);
        m.slider("VOL", &mut vol, 0.0, 1.0, 0.25);
        m.choice("MODE", &["A", "B"], &mut choice);
    }
    assert!(flag);
}

#[test]
fn key_capture_row_draws_inline_button_icons_per_pad_family() {
    use voidlith::assets::{SpriteSheet, Tag};
    use voidlith::input::ButtonIconSet;

    let mut cfg = Config::new("menu-key-icons");
    cfg.gfx = GfxConfig::headless_test((200, 80));
    cfg.audio = false;

    #[derive(Clone)]
    struct Empty;
    impl Game for Empty {
        fn update(&mut self, _ctx: &mut Ctx) {}
        fn draw(&self, _frame: &mut Frame) {}
    }

    let mut h = HeadlessGame::without_gpu(&cfg, 1, |_| Empty).unwrap();
    let px = [255u8; 8 * 8 * 4];
    let xbox_sprite = h.engine.renderer.add_sprite(8, 8, &px, None, (0, 0)).unwrap();
    let ps_sprite = h.engine.renderer.add_sprite(8, 8, &px, None, (0, 0)).unwrap();
    let sheet = SpriteSheet {
        frames: vec![xbox_sprite, ps_sprite],
        durations_ms: vec![100, 100],
        tags: vec![
            Tag { name: "xbox_south".into(), from: 0, to: 0, ..Default::default() },
            Tag { name: "playstation_south".into(), from: 1, to: 1, ..Default::default() },
        ],
        size: (8, 8),
        ..Default::default()
    };
    let icons = h.engine.renderer.set_button_icons(&sheet).unwrap();
    assert_eq!(icons, ButtonIconSet::from_sheet(&sheet));
    h.engine.input.set_button_icons(icons);
    h.engine.input.bind("jump", [Button::Key(Key::Space), Button::Pad(PadButton::South)]);

    let style = UiStyle::default();
    let state = MenuState::new();
    let rect = Rect { x: 8, y: 8, w: 180, h: 40 };

    // Xbox family -> draws xbox_sprite inline in key_capture slot 1.
    h.engine.input.set_pad_family(0, PadFamily::Xbox);
    {
        let mut frame = h.engine.renderer.begin_frame().with_input(&h.engine.input);
        {
            let mut m = frame.menu_column(rect, &style, &state);
            m.key_capture("JUMP", "jump", 1);
        }
        assert!(frame.d.overlay.iter().any(|s| s.sprite == xbox_sprite.0), "expected xbox_south inline icon sprite");
        assert!(!frame.d.overlay.iter().any(|s| s.sprite == ps_sprite.0));
    }

    // PlayStation family -> swaps to ps_sprite inline in key_capture slot 1.
    h.engine.input.set_pad_family(0, PadFamily::PlayStation);
    {
        let mut frame = h.engine.renderer.begin_frame().with_input(&h.engine.input);
        {
            let mut m = frame.menu_column(rect, &style, &state);
            m.key_capture("JUMP", "jump", 1);
        }
        assert!(frame.d.overlay.iter().any(|s| s.sprite == ps_sprite.0), "expected playstation_south inline icon sprite");
        assert!(!frame.d.overlay.iter().any(|s| s.sprite == xbox_sprite.0));
    }
}
