//! Pure-CPU seam tests for conflict-aware control capture(), rebind(), swap_rebind(),
//! hint updates, and Player Prefs binding overlay/reset.

use voidlith_sim::input::{Button, Input, InputDevice, Key, Label, MouseButton, PadButton, RebindConflict};
use voidlith_sim::prefs::{PlayerPrefs, WindowPrefs};

#[test]
fn capture_swallows_key_mouse_and_pad_presses_from_actions_and_raw_queries() {
    let mut input = Input::default();
    input.bind("jump", [Key::Space]);
    input.bind("jump", [PadButton::South]);
    input.bind("fire", [MouseButton::Left]);

    // A key already pressed on this tick (for example Enter opening a rebind prompt) must not
    // be falsely captured on the tick capture() is first armed.
    input.set_key(Key::Enter, true);
    input.begin_tick();
    assert!(input.key_pressed(Key::Enter));
    assert!(!input.is_capturing());
    assert_eq!(input.capture(), None);
    assert!(input.is_capturing());

    // Key-repeat on an already-held key does not trigger capture.
    input.set_key(Key::Enter, true);
    input.begin_tick();
    assert_eq!(input.capture(), None);
    assert!(input.is_capturing());
    input.set_key(Key::Enter, false);
    input.begin_tick();

    // 1) Keyboard capture: press Key::Space (currently bound to "jump").
    // It must be captured once and completely swallowed from actions, raw queries, and hotkeys.
    input.set_key(Key::Space, true);
    assert!(!input.frame_pressed(Key::Space), "captured press must not fire engine hotkeys");
    input.begin_tick();
    assert!(!input.down("jump"));
    assert!(!input.pressed("jump"));
    assert!(!input.released("jump"));
    assert!(!input.key_down(Key::Space));
    assert!(!input.key_pressed(Key::Space));
    assert!(!input.key_released(Key::Space));
    assert!(!input.player(0).down("jump"));
    assert!(!input.player(0).pressed("jump"));
    assert_eq!(input.capture(), Some(Button::Key(Key::Space)));
    assert!(!input.is_capturing(), "capture returns to idle after delivering one button");

    // Holding and then releasing the captured key must not trigger gameplay hold or release.
    input.begin_tick();
    assert!(!input.down("jump") && !input.key_down(Key::Space));
    input.set_key(Key::Space, false);
    input.begin_tick();
    assert!(!input.released("jump") && !input.key_released(Key::Space));

    // The next press after release is a normal gameplay press again.
    input.set_key(Key::Space, true);
    input.begin_tick();
    assert!(input.pressed("jump") && input.down("jump") && input.key_pressed(Key::Space));
    input.set_key(Key::Space, false);
    input.begin_tick();

    // 2) Mouse button capture: tap MouseButton::Left (pressed & released before tick).
    assert_eq!(input.capture(), None);
    input.set_mouse_button(MouseButton::Left, true);
    input.set_mouse_button(MouseButton::Left, false);
    input.begin_tick();
    assert!(!input.down("fire") && !input.pressed("fire") && !input.released("fire"));
    assert!(!input.mouse_down(MouseButton::Left) && !input.mouse_pressed(MouseButton::Left) && !input.mouse_released(MouseButton::Left));
    assert_eq!(input.capture(), Some(Button::Mouse(MouseButton::Left)));
    assert!(!input.is_capturing());

    // 3) Pad button capture: press PadButton::South (currently bound to "jump").
    assert_eq!(input.capture(), None);
    input.set_pad_button(PadButton::South, true);
    input.begin_tick();
    assert!(!input.down("jump") && !input.pressed("jump") && !input.released("jump"));
    assert!(!input.pad_down(PadButton::South) && !input.pad_pressed(PadButton::South));
    assert!(!input.player(0).pad_down(PadButton::South) && !input.player(0).pad_pressed(PadButton::South));
    assert_eq!(input.capture(), Some(Button::Pad(PadButton::South)));
    assert!(!input.is_capturing());

    // Releasing the captured pad button must not report pad_released or player(0).pad_released.
    input.set_pad_button(PadButton::South, false);
    input.begin_tick();
    assert!(!input.released("jump") && !input.pad_released(PadButton::South) && !input.player(0).pad_released(PadButton::South));
}

#[test]
fn cancel_capture_disarms_and_delivers_subsequent_presses_to_gameplay() {
    let mut input = Input::default();
    input.bind("jump", [Key::Space]);

    assert_eq!(input.capture(), None);
    assert!(input.is_capturing());
    input.cancel_capture();
    assert!(!input.is_capturing());

    input.set_key(Key::Space, true);
    input.begin_tick();
    assert!(input.pressed("jump") && input.down("jump") && input.key_pressed(Key::Space));
}

#[test]
fn rebind_replaces_slot_reports_conflict_without_stealing_and_updates_hints() {
    let mut input = Input::default();
    input.bind("jump", [Key::Space]);
    input.bind("jump", [PadButton::South]);
    input.bind("dig", [Key::J]);
    input.bind("dig", [PadButton::West]);

    assert_eq!(input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Keyboard), "SPACE JUMP  J DIG");
    assert_eq!(input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Gamepad), "A JUMP  X DIG");

    // Non-conflicting rebind of key slot 0 and pad slot 1.
    assert_eq!(input.rebind("jump", 0, Key::W), Ok(()));
    assert_eq!(input.rebind("jump", 1, PadButton::North), Ok(()));
    assert_eq!(input.bindings("jump"), vec![Button::Key(Key::W), Button::Pad(PadButton::North)]);
    assert_eq!(input.binding_slot("jump", 0), Some(Button::Key(Key::W)));
    assert_eq!(input.binding_slot("jump", 1), Some(Button::Pad(PadButton::North)));
    assert_eq!(input.label_on("jump", InputDevice::Keyboard), Some(Label::One("W")));
    assert_eq!(input.label_on("jump", InputDevice::Gamepad), Some(Label::One("Y")));
    assert_eq!(input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Keyboard), "W JUMP  J DIG");
    assert_eq!(input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Gamepad), "Y JUMP  X DIG");

    // Rebinding the same (action, slot) to its existing button is an idempotent Ok(()).
    assert_eq!(input.rebind("jump", 0, Key::W), Ok(()));

    // Old default key no longer triggers "jump"; new key does.
    input.set_key(Key::Space, true);
    input.begin_tick();
    assert!(!input.pressed("jump"));
    input.set_key(Key::Space, false);
    input.set_key(Key::W, true);
    input.begin_tick();
    assert!(input.pressed("jump"));
    input.set_key(Key::W, false);
    input.begin_tick();

    // Conflicting rebind: "dig" slot 0 requests Key::W, currently held by "jump" slot 0.
    let err = input.rebind("dig", 0, Key::W).unwrap_err();
    assert_eq!(
        err,
        RebindConflict {
            action: "jump".to_string(),
            slot: 0,
            button: Button::Key(Key::W),
        }
    );
    // Neither action was modified (no silent stealing!).
    assert_eq!(input.bindings("jump"), vec![Button::Key(Key::W), Button::Pad(PadButton::North)]);
    assert_eq!(input.bindings("dig"), vec![Button::Key(Key::J), Button::Pad(PadButton::West)]);
    assert_eq!(input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Keyboard), "W JUMP  J DIG");

    // Same-action duplicate-slot conflict is also caught cleanly.
    let self_err = input.rebind("jump", 1, Key::W).unwrap_err();
    assert_eq!(
        self_err,
        RebindConflict {
            action: "jump".to_string(),
            slot: 0,
            button: Button::Key(Key::W),
        }
    );
}

#[test]
fn swap_rebind_exchanges_conflicting_slots_and_updates_hints_immediately() {
    let mut input = Input::default();
    input.bind("jump", [Key::Space]);
    input.bind("jump", [PadButton::South]);
    input.bind("dig", [Key::J]);
    input.bind("dig", [PadButton::West]);

    // Swap keyboard slot 0 between "jump" (Space) and "dig" (J).
    let swapped = input.swap_rebind("jump", 0, Key::J);
    assert_eq!(
        swapped,
        Some(RebindConflict {
            action: "dig".to_string(),
            slot: 0,
            button: Button::Key(Key::J),
        })
    );
    assert_eq!(input.bindings("jump"), vec![Button::Key(Key::J), Button::Pad(PadButton::South)]);
    assert_eq!(input.bindings("dig"), vec![Button::Key(Key::Space), Button::Pad(PadButton::West)]);
    assert_eq!(input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Keyboard), "J JUMP  SPACE DIG");

    // Swap gamepad slot 1 between "jump" (South) and "dig" (West).
    let pad_swapped = input.swap_rebind("jump", 1, PadButton::West);
    assert_eq!(
        pad_swapped,
        Some(RebindConflict {
            action: "dig".to_string(),
            slot: 1,
            button: Button::Pad(PadButton::West),
        })
    );
    assert_eq!(input.bindings("jump"), vec![Button::Key(Key::J), Button::Pad(PadButton::West)]);
    assert_eq!(input.bindings("dig"), vec![Button::Key(Key::Space), Button::Pad(PadButton::South)]);
    assert_eq!(input.hint_on("{jump} JUMP  {dig} DIG", InputDevice::Gamepad), "X JUMP  A DIG");

    // Non-conflicting swap_rebind returns None and applies normally.
    assert_eq!(input.swap_rebind("dig", 0, Key::F), None);
    assert_eq!(input.binding_slot("dig", 0), Some(Button::Key(Key::F)));
}

#[test]
fn apply_bindings_overlays_player_prefs_and_reset_restores_defaults_including_home_end_tokens() {
    // Regression guard: Home and End keys round-trip through pref tokens cleanly.
    for btn in [Button::Key(Key::Home), Button::Key(Key::End), Button::Mouse(MouseButton::Right), Button::Pad(PadButton::R2)] {
        let token = btn.to_pref_token();
        assert_eq!(Button::from_pref_token(token), Some(btn), "token {token} must round-trip");
    }

    let mut prefs = PlayerPrefs::default();
    prefs.set_binding("jump", vec![Button::Key(Key::Home), Button::Pad(PadButton::North)]);
    prefs.set_binding("dig", vec![Button::Key(Key::End), Button::Pad(PadButton::East)]);
    let roundtrip = PlayerPrefs::from_json(&prefs.to_json_pretty(), WindowPrefs::default()).unwrap();

    let mut input = Input::default();
    input.bind("jump", [Key::Space]);
    input.bind("jump", [PadButton::South]);
    input.bind("dig", [Key::J]);
    input.bind("dig", [PadButton::West]);

    input.apply_bindings(roundtrip.bindings());
    assert_eq!(input.hint_on("{jump}/{dig}", InputDevice::Keyboard), "HOME/END");
    assert_eq!(input.hint_on("{jump}/{dig}", InputDevice::Gamepad), "Y/B");

    input.reset_binding("jump");
    assert_eq!(input.hint_on("{jump}/{dig}", InputDevice::Keyboard), "SPACE/END");
    assert_eq!(input.hint_on("{jump}/{dig}", InputDevice::Gamepad), "A/B");

    input.reset_bindings();
    assert_eq!(input.hint_on("{jump}/{dig}", InputDevice::Keyboard), "SPACE/J");
    assert_eq!(input.hint_on("{jump}/{dig}", InputDevice::Gamepad), "A/X");
}

#[test]
fn swap_rebind_never_creates_duplicate_buttons_in_conflicting_action() {
    let mut input = Input::default();
    input.bind("jump", [Key::Space]);
    input.bind("dig", [Key::Space, Key::J]);

    // Swapping jump[0] (Space) to Key::J conflicts with dig[1]; dig already has Space in slot 0,
    // so swap_rebind must remove dig[1] instead of duplicating Space into [Space, Space].
    let conflict = input.swap_rebind("jump", 0, Key::J);
    assert!(conflict.is_some());
    assert_eq!(input.bindings("jump"), vec![Button::Key(Key::J)]);
    assert_eq!(input.bindings("dig"), vec![Button::Key(Key::Space)]);
}
