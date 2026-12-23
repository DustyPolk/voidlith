//! HeadlessGame integration tests for conflict-aware control capture(), rebind(),
//! swap_rebind(), Player Prefs persistence across restarts, hint updates, and
//! World Save non-interference.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voidlith::engine::PREFS_FILE;
use voidlith::headless::HeadlessGame;
use voidlith::input::{Button, InputDevice, Key, PadButton, RebindConflict};
use voidlith::prelude::*;

fn unique_temp_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voidlith-rebind-{tag}-{}-{id}", std::process::id()));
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

#[derive(Clone, Default)]
struct RebindGame {
    jumps: u32,
    digs: u32,
    dashes: u32,
    capturing: bool,
    captured: Option<Button>,
}

impl RebindGame {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.input.bind("jump", [Key::Space]);
        ctx.input.bind("jump", [PadButton::South]);
        ctx.input.bind("dig", [Key::J]);
        ctx.input.bind("dig", [PadButton::West]);
        ctx.input.bind("dash", [Key::Shift]);
        RebindGame::default()
    }
}

impl Game for RebindGame {
    fn update(&mut self, ctx: &mut Ctx) {
        if self.capturing {
            if let Some(btn) = ctx.input.capture() {
                self.captured = Some(btn);
                self.capturing = false;
            }
        }
        if ctx.input.pressed("jump") {
            self.jumps += 1;
        }
        if ctx.input.pressed("dig") {
            self.digs += 1;
        }
        if ctx.input.pressed("dash") {
            self.dashes += 1;
        }
    }

    fn draw(&self, _frame: &mut Frame) {}
}

fn base_cfg(dir: &std::path::Path) -> Config {
    let mut cfg = Config::new("rebind-test").user_dir(dir);
    cfg.gfx = GfxConfig::headless_test((64, 36));
    cfg.audio = false;
    cfg
}

#[test]
fn headless_capture_rebind_swap_persists_across_restart_and_updates_hints() {
    let dir = TempDir::new("restart");

    // Boot 1: verify default bindings, capture key & pad buttons without triggering actions,
    // rebind two actions, swap them through reported conflicts, and persist via Player Prefs.
    {
        let cfg = base_cfg(dir.path());
        let mut h = HeadlessGame::without_gpu(&cfg, 1, RebindGame::init).unwrap();
        assert!(h.engine.assert_no_errors().is_ok());

        assert_eq!(h.engine.input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Keyboard), "SPACE JUMP  J DIG");
        assert_eq!(h.engine.input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Gamepad), "A JUMP  X DIG");

        // Sanity check: default bindings fire gameplay actions.
        h.tap_key(Key::Space);
        h.tap_key(Key::J);
        assert_eq!((h.engine.game.jumps, h.engine.game.digs), (1, 1));

        // Capture a currently-bound key (Key::Shift -> "dash"): must be swallowed without firing "dash".
        h.engine.game.capturing = true;
        h.step(); // arms capture() inside update
        assert!(h.engine.input.is_capturing());
        h.tap_key(Key::Shift);
        assert_eq!(h.engine.game.captured.take(), Some(Button::Key(Key::Shift)));
        assert_eq!(h.engine.game.dashes, 0, "captured key press must not trigger gameplay action");
        assert!(!h.engine.input.is_capturing());

        // Capture Key::W and rebind "jump" slot 0 to it.
        h.engine.game.capturing = true;
        h.step();
        h.tap_key(Key::W);
        let captured_key = h.engine.game.captured.take().expect("expected captured key");
        assert_eq!(captured_key, Button::Key(Key::W));
        assert_eq!(h.engine.ctx().rebind("jump", 0, captured_key), Ok(()));
        assert_eq!(h.engine.input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Keyboard), "W JUMP  J DIG");

        // Capture a pad button (PadButton::North) and rebind "jump" slot 1 to it.
        h.engine.game.capturing = true;
        h.step();
        h.engine.input.set_pad_button(PadButton::North, true);
        h.step();
        h.engine.input.set_pad_button(PadButton::North, false);
        let captured_pad = h.engine.game.captured.take().expect("expected captured pad button");
        assert_eq!(captured_pad, Button::Pad(PadButton::North));
        assert_eq!(h.engine.ctx().rebind("jump", 1, captured_pad), Ok(()));
        assert_eq!(h.engine.input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Gamepad), "Y JUMP  X DIG");

        // Attempt to rebind "dig" slot 0 to Key::W -> must report conflict with "jump" slot 0 without stealing it.
        let key_conflict = h.engine.ctx().rebind("dig", 0, Key::W).unwrap_err();
        assert_eq!(
            key_conflict,
            RebindConflict {
                action: "jump".to_string(),
                slot: 0,
                button: Button::Key(Key::W),
            }
        );
        assert_eq!(h.engine.input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Keyboard), "W JUMP  J DIG");

        // Swap keyboard slots through the reported conflict: "dig" gets W, "jump" gets J.
        let swapped = h.engine.ctx().swap_rebind("dig", 0, key_conflict.button);
        assert_eq!(swapped, Some(key_conflict));
        assert_eq!(h.engine.input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Keyboard), "J JUMP  W DIG");

        // Attempt to rebind "dig" slot 1 to PadButton::North -> conflict with "jump" slot 1, then swap.
        let pad_conflict = h.engine.ctx().rebind("dig", 1, PadButton::North).unwrap_err();
        assert_eq!(
            pad_conflict,
            RebindConflict {
                action: "jump".to_string(),
                slot: 1,
                button: Button::Pad(PadButton::North),
            }
        );
        let pad_swapped = h.engine.ctx().swap_rebind("dig", 1, pad_conflict.button);
        assert_eq!(pad_swapped, Some(pad_conflict));
        assert_eq!(h.engine.input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Gamepad), "X JUMP  Y DIG");

        assert!(dir.path().join(PREFS_FILE).is_file(), "prefs.json must persist rebound bindings");
        assert!(h.engine.assert_no_errors().is_ok());
    }

    // Boot 2: fresh engine against the same user_dir calling the SAME init (default bind() calls).
    // Persisted bindings must cleanly overlay defaults!
    let cfg = base_cfg(dir.path());
    let mut h2 = HeadlessGame::without_gpu(&cfg, 1, RebindGame::init).unwrap();
    assert!(h2.engine.assert_no_errors().is_ok());

    // Hints immediately reflect persisted bindings on both devices.
    assert_eq!(h2.engine.input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Keyboard), "J JUMP  W DIG");
    assert_eq!(h2.engine.input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Gamepad), "X JUMP  Y DIG");

    // Old defaults no longer fire "jump".
    h2.tap_key(Key::Space);
    h2.engine.input.set_pad_button(PadButton::South, true);
    h2.step();
    h2.engine.input.set_pad_button(PadButton::South, false);
    h2.step();
    assert_eq!((h2.engine.game.jumps, h2.engine.game.digs), (0, 0), "old defaults must not trigger rebound actions");

    // Persisted keyboard bindings fire the swapped actions.
    h2.tap_key(Key::J);
    assert_eq!((h2.engine.game.jumps, h2.engine.game.digs), (1, 0), "persisted Key::J must trigger jump");
    h2.tap_key(Key::W);
    assert_eq!((h2.engine.game.jumps, h2.engine.game.digs), (1, 1), "persisted Key::W must trigger dig");

    // Persisted gamepad bindings fire the swapped actions and switch active device hint.
    h2.engine.input.set_pad_button(PadButton::West, true);
    h2.step();
    h2.engine.input.set_pad_button(PadButton::West, false);
    h2.step();
    assert_eq!(h2.engine.game.jumps, 2, "persisted PadButton::West must trigger jump");
    assert_eq!(h2.engine.input.hint("{jump} JUMP  {dig} DIG"), "X JUMP  Y DIG");

    h2.engine.input.set_pad_button(PadButton::North, true);
    h2.step();
    h2.engine.input.set_pad_button(PadButton::North, false);
    h2.step();
    assert_eq!(h2.engine.game.digs, 2, "persisted PadButton::North must trigger dig");
}

#[test]
fn world_save_never_overwrites_persisted_bindings_and_clear_restores_defaults() {
    let dir_a = TempDir::new("save-a");
    let dir_b = TempDir::new("save-b");

    // Engine A uses default bindings and creates a World Save.
    let cfg_a = base_cfg(dir_a.path());
    let mut a = HeadlessGame::without_gpu(&cfg_a, 1, RebindGame::init).unwrap();
    a.step_ticks(2);
    let save_from_a = a.engine.save_world_cpu().expect("capture WorldSave CPU");

    // Engine B rebinds jump and dig.
    let cfg_b = base_cfg(dir_b.path());
    let mut b = HeadlessGame::without_gpu(&cfg_b, 1, RebindGame::init).unwrap();
    assert_eq!(b.engine.rebind("jump", 0, Key::F), Ok(()));
    assert_eq!(b.engine.rebind("dig", 0, Key::G), Ok(()));
    assert_eq!(b.engine.input.hint_on("{jump}/{dig}", InputDevice::Keyboard), "F/G");

    // Loading Engine A's World Save into Engine B must NEVER overwrite Engine B's bindings or Player Prefs.
    b.engine.load_world(&save_from_a).expect("load WorldSave");
    assert_eq!(b.engine.input.hint_on("{jump}/{dig}", InputDevice::Keyboard), "F/G");
    b.tap_key(Key::F);
    b.tap_key(Key::G);
    assert_eq!((b.engine.game.jumps, b.engine.game.digs), (1, 1));

    // Clearing bindings via prefs_mut() restores registered defaults immediately and persists across restart.
    b.engine.prefs_mut().clear_all_bindings();
    assert_eq!(b.engine.input.hint_on("{jump}/{dig}", InputDevice::Keyboard), "SPACE/J");
    drop(b);

    let b2 = HeadlessGame::without_gpu(&cfg_b, 1, RebindGame::init).unwrap();
    assert_eq!(b2.engine.input.hint_on("{jump}/{dig}", InputDevice::Keyboard), "SPACE/J");
}
