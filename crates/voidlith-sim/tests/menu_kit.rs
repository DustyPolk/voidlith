//! Pure-CPU seam tests for the immediate-mode Menu Kit (`voidlith_sim::menu`):
//! focus navigation, column/row/sub-row layout, all 7 controls, multi-input parity
//! (keyboard, gamepad D-pad/stick, mouse), custom UI action overrides, and pixel-grid bounds.

use glam::Vec2;
use voidlith_sim::assets::Rect;
use voidlith_sim::input::{
    Button, Input, Key, MouseButton, PadAxis, PadButton, RebindConflict, TextField, UI_ACCEPT,
    UI_BACK, UI_DOWN, UI_LEFT, UI_RIGHT, UI_UP,
};
use voidlith_sim::menu::{
    KeyCaptureOutcome, ListResult, Menu, MenuState, TextFieldResult, UiStyle,
};

#[derive(Clone, Debug, PartialEq)]
struct SampleMenuModel {
    play_clicks: u32,
    vsync: bool,
    volume: f32,
    difficulty: usize,
    slot: usize,
    slot_activated: Option<usize>,
    name: TextField,
    name_submitted: bool,
    rebound_jump: Option<Button>,
    swapped_dig: Option<Button>,
    saw_conflict: bool,
    back_count: u32,
}

impl Default for SampleMenuModel {
    fn default() -> Self {
        let mut name = TextField::with_max_chars(16);
        name.set_text("A");
        Self {
            play_clicks: 0,
            vsync: false,
            volume: 0.5,
            difficulty: 0,
            slot: 0,
            slot_activated: None,
            name,
            name_submitted: false,
            rebound_jump: None,
            swapped_dig: None,
            saw_conflict: false,
            back_count: 0,
        }
    }
}

const MENU_RECT: Rect = Rect { x: 10, y: 10, w: 200, h: 160 };
const DIFFS: &[&str] = &["EASY", "NORMAL", "HARD"];
const SLOTS: &[&str] = &["SLOT 1", "SLOT 2", "SLOT 3", "SLOT 4"];

fn step_sample_menu(
    model: &mut SampleMenuModel,
    state: &mut MenuState,
    style: &UiStyle,
    input: &mut Input,
) {
    let mut m = Menu::column(MENU_RECT, style, state, input);
    if m.button("PLAY") {
        model.play_clicks += 1;
    }
    m.toggle("VSYNC", &mut model.vsync);
    m.slider("MUSIC", &mut model.volume, 0.0, 1.0, 0.25);
    m.choice("DIFF", DIFFS, &mut model.difficulty);
    let list_res: ListResult = m.list("SAVES", SLOTS, 2, &mut model.slot);
    if list_res.activated {
        model.slot_activated = Some(model.slot);
    }
    match m.key_capture("JUMP", "jump", 0) {
        KeyCaptureOutcome::Rebound(b) => model.rebound_jump = Some(b),
        KeyCaptureOutcome::Conflict(_) => model.saw_conflict = true,
        KeyCaptureOutcome::Swapped { button, .. } => model.swapped_dig = Some(button),
        _ => {}
    }
    match m.key_capture("DIG", "dig", 0) {
        KeyCaptureOutcome::Conflict(_) => model.saw_conflict = true,
        KeyCaptureOutcome::Swapped { button, .. } => model.swapped_dig = Some(button),
        _ => {}
    }
    let tf_res: TextFieldResult = m.text_field("NAME", &mut model.name);
    if tf_res.submitted {
        model.name_submitted = true;
    }
    if m.back_pressed() {
        model.back_count += 1;
    }
}

fn new_input() -> Input {
    let mut input = Input::default();
    input.bind("jump", [Button::Key(Key::Space), Button::Pad(PadButton::South)]);
    input.bind("dig", [Button::Key(Key::J), Button::Pad(PadButton::West)]);
    input
}

fn tap_key(
    model: &mut SampleMenuModel,
    state: &mut MenuState,
    style: &UiStyle,
    input: &mut Input,
    key: Key,
) {
    input.set_key(key, true);
    input.begin_tick();
    step_sample_menu(model, state, style, input);
    input.set_key(key, false);
    input.begin_tick();
    step_sample_menu(model, state, style, input);
}

fn tap_pad(
    model: &mut SampleMenuModel,
    state: &mut MenuState,
    style: &UiStyle,
    input: &mut Input,
    btn: PadButton,
) {
    input.set_pad_button(btn, true);
    input.begin_tick();
    step_sample_menu(model, state, style, input);
    input.set_pad_button(btn, false);
    input.begin_tick();
    step_sample_menu(model, state, style, input);
}

fn click_at(
    model: &mut SampleMenuModel,
    state: &mut MenuState,
    style: &UiStyle,
    input: &mut Input,
    pos: Vec2,
) {
    input.set_mouse_screen(pos);
    input.set_mouse_button(MouseButton::Left, true);
    input.begin_tick();
    step_sample_menu(model, state, style, input);
    input.set_mouse_button(MouseButton::Left, false);
    input.begin_tick();
    step_sample_menu(model, state, style, input);
}

fn rect_center(r: Rect) -> Vec2 {
    Vec2::new(r.x as f32 + r.w as f32 * 0.5, r.y as f32 + r.h as f32 * 0.5)
}

#[test]
fn pure_cpu_keyboard_gamepad_and_mouse_produce_identical_menu_outcomes() {
    let style = UiStyle::default();

    // --- 1. Keyboard run ---
    let (kb_model, kb_jump, kb_dig) = {
        let mut model = SampleMenuModel::default();
        let mut state = MenuState::new();
        let mut input = new_input();
        input.begin_tick();
        step_sample_menu(&mut model, &mut state, &style, &mut input);

        // 0: PLAY button -> accept
        tap_key(&mut model, &mut state, &style, &mut input, Key::Enter);
        // 1: VSYNC toggle -> down, accept
        tap_key(&mut model, &mut state, &style, &mut input, Key::Down);
        tap_key(&mut model, &mut state, &style, &mut input, Key::Enter);
        // 2: MUSIC slider -> down, right (+0.25 => 0.75)
        tap_key(&mut model, &mut state, &style, &mut input, Key::Down);
        tap_key(&mut model, &mut state, &style, &mut input, Key::Right);
        // 3: DIFF choice -> down, right (0 -> 1 => NORMAL), right (1 -> 2 => HARD)
        tap_key(&mut model, &mut state, &style, &mut input, Key::Down);
        tap_key(&mut model, &mut state, &style, &mut input, Key::Right);
        tap_key(&mut model, &mut state, &style, &mut input, Key::Right);
        // 4: SAVES list (4 items, 2 visible) -> down to list, down x2 (0 -> 1 -> 2), accept
        tap_key(&mut model, &mut state, &style, &mut input, Key::Down);
        tap_key(&mut model, &mut state, &style, &mut input, Key::Down);
        tap_key(&mut model, &mut state, &style, &mut input, Key::Down);
        tap_key(&mut model, &mut state, &style, &mut input, Key::Enter);
        // Advance out of list (2 -> 3, then next Down leaves list to 5: JUMP key_capture)
        tap_key(&mut model, &mut state, &style, &mut input, Key::Down);
        tap_key(&mut model, &mut state, &style, &mut input, Key::Down);
        // Actually wait: keep slot at 2? Let's re-select 2 or test slot=3!
        // Re-check: if we advance through 3 to leave list, slot becomes 3, then activate at 3 instead:
        // Wait: let's activate slot 3 in all three modes so list scrolling past visible_rows=2 is verified!
        tap_key(&mut model, &mut state, &style, &mut input, Key::Up); // back into list (slot stays 3)
        tap_key(&mut model, &mut state, &style, &mut input, Key::Enter); // activate slot 3!
        tap_key(&mut model, &mut state, &style, &mut input, Key::Down); // leave list -> 5: JUMP
        // 5: JUMP key_capture -> accept to arm, press Key::K -> clean rebind
        tap_key(&mut model, &mut state, &style, &mut input, Key::Enter);
        tap_key(&mut model, &mut state, &style, &mut input, Key::K);
        // 6: DIG key_capture -> down, accept to arm, press Key::K -> conflict with JUMP -> accept SWAP
        tap_key(&mut model, &mut state, &style, &mut input, Key::Down);
        tap_key(&mut model, &mut state, &style, &mut input, Key::Enter);
        tap_key(&mut model, &mut state, &style, &mut input, Key::K);
        tap_key(&mut model, &mut state, &style, &mut input, Key::Enter); // confirms Swap
        // 7: NAME text_field -> down, accept to edit, type "BC", submit with Enter
        tap_key(&mut model, &mut state, &style, &mut input, Key::Down);
        tap_key(&mut model, &mut state, &style, &mut input, Key::Enter);
        input.type_text("BC");
        input.begin_tick();
        step_sample_menu(&mut model, &mut state, &style, &mut input);
        tap_key(&mut model, &mut state, &style, &mut input, Key::Enter);
        // ui_back after exiting edit mode
        tap_key(&mut model, &mut state, &style, &mut input, Key::Escape);

        (model, input.binding_slot("jump", 0), input.binding_slot("dig", 0))
    };

    assert_eq!(kb_model.play_clicks, 1);
    assert!(kb_model.vsync);
    assert_eq!(kb_model.volume, 0.75);
    assert_eq!(kb_model.difficulty, 2);
    assert_eq!(kb_model.slot, 3);
    assert_eq!(kb_model.slot_activated, Some(3));
    assert_eq!(kb_model.name.text(), "ABC");
    assert!(kb_model.name_submitted);
    assert!(kb_model.saw_conflict);
    assert_eq!(kb_jump, Some(Button::Key(Key::J)));
    assert_eq!(kb_dig, Some(Button::Key(Key::K)));
    assert_eq!(kb_model.back_count, 1);

    // --- 2. Gamepad run (D-pad + LeftStick + South + East) ---
    let (pad_model, pad_jump, pad_dig) = {
        let mut model = SampleMenuModel::default();
        let mut state = MenuState::new();
        let mut input = new_input();
        input.begin_tick();
        step_sample_menu(&mut model, &mut state, &style, &mut input);

        // 0: PLAY -> South
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::South);
        // 1: VSYNC -> LeftStick down + South
        input.set_pad_axis(PadAxis::LeftY, 0.8);
        input.begin_tick();
        step_sample_menu(&mut model, &mut state, &style, &mut input);
        input.set_pad_axis(PadAxis::LeftY, 0.0);
        input.begin_tick();
        step_sample_menu(&mut model, &mut state, &style, &mut input);
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::South);
        // 2: MUSIC -> DPadDown, DPadRight (+0.25 => 0.75)
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::DPadDown);
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::DPadRight);
        // 3: DIFF -> DPadDown, LeftStick right x2
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::DPadDown);
        for _ in 0..2 {
            input.set_pad_axis(PadAxis::LeftX, 0.85);
            input.begin_tick();
            step_sample_menu(&mut model, &mut state, &style, &mut input);
            input.set_pad_axis(PadAxis::LeftX, 0.0);
            input.begin_tick();
            step_sample_menu(&mut model, &mut state, &style, &mut input);
        }
        // 4: SAVES -> DPadDown to list, DPadDown x3 to slot 3, South to activate, DPadDown to leave
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::DPadDown);
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::DPadDown);
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::DPadDown);
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::DPadDown);
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::South);
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::DPadDown);
        // 5: JUMP -> South to arm, capture Key::K (to match exact binding parity)
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::South);
        tap_key(&mut model, &mut state, &style, &mut input, Key::K);
        // 6: DIG -> DPadDown, South to arm, capture Key::K -> conflict -> South confirms Swap
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::DPadDown);
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::South);
        tap_key(&mut model, &mut state, &style, &mut input, Key::K);
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::South);
        // 7: NAME -> DPadDown, South to edit, type "BC", South to submit
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::DPadDown);
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::South);
        input.type_text("BC");
        input.begin_tick();
        step_sample_menu(&mut model, &mut state, &style, &mut input);
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::South);
        // ui_back -> East
        tap_pad(&mut model, &mut state, &style, &mut input, PadButton::East);

        (model, input.binding_slot("jump", 0), input.binding_slot("dig", 0))
    };

    assert_eq!(pad_model, kb_model);
    assert_eq!((pad_jump, pad_dig), (kb_jump, kb_dig));

    // --- 3. Mouse run ---
    let (mouse_model, mouse_jump, mouse_dig) = {
        let mut model = SampleMenuModel::default();
        let mut state = MenuState::new();
        let mut input = new_input();
        input.begin_tick();
        step_sample_menu(&mut model, &mut state, &style, &mut input);

        // 0: PLAY -> click center
        let r0 = state.item_rect(0).unwrap();
        click_at(&mut model, &mut state, &style, &mut input, rect_center(r0));
        // 1: VSYNC -> click center
        let r1 = state.item_rect(1).unwrap();
        click_at(&mut model, &mut state, &style, &mut input, rect_center(r1));
        // 2: MUSIC -> click slider track at 75%
        let r2 = state.item_rect(2).unwrap();
        let track = style.slider_track_rect(r2);
        let target_x = track.x as f32 + track.w as f32 * 0.75;
        let target_y = track.y as f32 + track.h as f32 * 0.5;
        click_at(&mut model, &mut state, &style, &mut input, Vec2::new(target_x, target_y));
        // 3: DIFF -> click right half twice (0 -> 1 -> 2)
        let r3 = state.item_rect(3).unwrap();
        let right_pt = Vec2::new(r3.x as f32 + r3.w as f32 - 4.0, r3.y as f32 + r3.h as f32 * 0.5);
        click_at(&mut model, &mut state, &style, &mut input, right_pt);
        click_at(&mut model, &mut state, &style, &mut input, right_pt);
        // 4: SAVES -> scroll down x2 using scroll-down button, then click bottom visible row (index 3)
        let r4 = state.item_rect(4).unwrap();
        let scroll_down = style.list_scroll_down_rect(r4, true);
        click_at(&mut model, &mut state, &style, &mut input, rect_center(scroll_down));
        click_at(&mut model, &mut state, &style, &mut input, rect_center(scroll_down));
        let row1_rect = style.list_row_rect(r4, true, 1);
        click_at(&mut model, &mut state, &style, &mut input, rect_center(row1_rect));
        // 5: JUMP -> click row to arm, press Key::K
        let r5 = state.item_rect(5).unwrap();
        click_at(&mut model, &mut state, &style, &mut input, rect_center(r5));
        tap_key(&mut model, &mut state, &style, &mut input, Key::K);
        // 6: DIG -> click row to arm, press Key::K -> conflict -> click [SWAP]
        let r6 = state.item_rect(6).unwrap();
        click_at(&mut model, &mut state, &style, &mut input, rect_center(r6));
        tap_key(&mut model, &mut state, &style, &mut input, Key::K);
        let swap_rect = style.conflict_swap_rect(r6);
        click_at(&mut model, &mut state, &style, &mut input, rect_center(swap_rect));
        // 7: NAME -> click row to edit, type "BC", click outside menu to submit
        let r7 = state.item_rect(7).unwrap();
        click_at(&mut model, &mut state, &style, &mut input, rect_center(r7));
        input.type_text("BC");
        input.begin_tick();
        step_sample_menu(&mut model, &mut state, &style, &mut input);
        click_at(&mut model, &mut state, &style, &mut input, Vec2::new(2.0, 2.0));
        // ui_back -> Escape (mouse has no dedicated back action, check back_count matches)
        tap_key(&mut model, &mut state, &style, &mut input, Key::Escape);

        (model, input.binding_slot("jump", 0), input.binding_slot("dig", 0))
    };

    assert_eq!(mouse_model, kb_model);
    assert_eq!((mouse_jump, mouse_dig), (kb_jump, kb_dig));
}

#[test]
fn idle_mouse_hover_does_not_steal_keyboard_focus_and_custom_ui_actions_override_defaults() {
    let style = UiStyle::default();
    let mut state = MenuState::new();
    let mut input = Input::default();
    // Bind custom ui_down to Key::N only; Key::Down must no longer navigate once overridden.
    input.bind(UI_DOWN, [Key::N]);
    input.bind(UI_UP, [Key::P]);
    input.bind(UI_ACCEPT, [Key::Y]);
    input.bind(UI_BACK, [Key::B]);
    input.bind(UI_LEFT, [Key::H]);
    input.bind(UI_RIGHT, [Key::L]);

    let run = |state: &mut MenuState, input: &mut Input| -> (bool, bool) {
        let mut m = Menu::column(MENU_RECT, &style, state, input);
        let a = m.button("A");
        let b = m.button("B");
        (a, b)
    };

    input.begin_tick();
    run(&mut state, &mut input);
    let r0 = state.item_rect(0).unwrap();

    // Move mouse over item 0; focus is 0.
    input.set_mouse_screen(rect_center(r0));
    input.begin_tick();
    run(&mut state, &mut input);
    assert_eq!(state.focus(), 0);

    // Default Key::Down is ignored because UI_DOWN was explicitly bound to Key::N.
    input.set_key(Key::Down, true);
    input.begin_tick();
    run(&mut state, &mut input);
    assert_eq!(state.focus(), 0);
    input.set_key(Key::Down, false);

    // Custom Key::N moves focus to 1 even though stationary mouse still sits over item 0!
    input.set_key(Key::N, true);
    input.begin_tick();
    run(&mut state, &mut input);
    assert_eq!(state.focus(), 1, "stationary mouse must not steal focus back from keyboard");
    input.set_key(Key::N, false);

    // Next tick with stationary mouse still keeps focus on 1.
    input.begin_tick();
    run(&mut state, &mut input);
    assert_eq!(state.focus(), 1);
}

#[test]
fn row_menu_and_sub_row_navigation_and_conflict_cancel() {
    let style = UiStyle::default();
    let mut state = MenuState::new();
    let mut input = Input::default();
    input.bind("a", [Key::F]);
    input.bind("b", [Key::G]);

    let mut clicks = [0u32; 3];
    let run_row = |state: &mut MenuState, input: &mut Input, clicks: &mut [u32; 3]| {
        let mut m = Menu::row(Rect { x: 0, y: 0, w: 180, h: 24 }, &style, state, input);
        if m.button("ONE") {
            clicks[0] += 1;
        }
        if m.button("TWO") {
            clicks[1] += 1;
        }
        if m.button("THREE") {
            clicks[2] += 1;
        }
    };

    input.begin_tick();
    run_row(&mut state, &mut input, &mut clicks);
    assert_eq!(state.focus(), 0);

    // Right moves focus 0 -> 1 -> 2 -> wraps to 0.
    for expected in [1, 2, 0] {
        input.set_key(Key::Right, true);
        input.begin_tick();
        run_row(&mut state, &mut input, &mut clicks);
        input.set_key(Key::Right, false);
        assert_eq!(state.focus(), expected);
    }

    // Left wraps 0 -> 2, accept activates THREE.
    input.set_key(Key::Left, true);
    input.begin_tick();
    run_row(&mut state, &mut input, &mut clicks);
    input.set_key(Key::Left, false);
    assert_eq!(state.focus(), 2);

    input.set_key(Key::Enter, true);
    input.begin_tick();
    run_row(&mut state, &mut input, &mut clicks);
    input.set_key(Key::Enter, false);
    assert_eq!(clicks, [0, 0, 1]);

    // Sub-row inside column + key_capture conflict cancel preserves bindings.
    let mut col_state = MenuState::new();
    let mut sub_clicks = [0u32; 2];
    let mut run_col = |col_state: &mut MenuState, input: &mut Input| -> KeyCaptureOutcome {
        let mut m = Menu::column(MENU_RECT, &style, col_state, input);
        let cap = m.key_capture("ACTION A", "a", 0);
        m.inline_row(2, |r| {
            if r.button("OK") {
                sub_clicks[0] += 1;
            }
            if r.button("CANCEL") {
                sub_clicks[1] += 1;
            }
        });
        cap
    };

    input.begin_tick();
    let _ = run_col(&mut col_state, &mut input);
    // Arm capture on ACTION A, press Key::G -> conflict with "b"
    input.set_key(Key::Enter, true);
    input.begin_tick();
    assert_eq!(run_col(&mut col_state, &mut input), KeyCaptureOutcome::Capturing);
    input.set_key(Key::Enter, false);

    input.set_key(Key::G, true);
    input.begin_tick();
    assert_eq!(
        run_col(&mut col_state, &mut input),
        KeyCaptureOutcome::Conflict(RebindConflict {
            action: "b".into(),
            slot: 0,
            button: Button::Key(Key::G),
        })
    );
    input.set_key(Key::G, false);

    // Escape cancels conflict without modifying bindings.
    input.set_key(Key::Escape, true);
    input.begin_tick();
    assert_eq!(run_col(&mut col_state, &mut input), KeyCaptureOutcome::Cancelled);
    input.set_key(Key::Escape, false);
    assert_eq!(input.binding_slot("a", 0), Some(Button::Key(Key::F)));
    assert_eq!(input.binding_slot("b", 0), Some(Button::Key(Key::G)));

    // Down moves to sub-row item 0 ("OK"), Right moves to sub-row item 1 ("CANCEL"), Enter activates it.
    input.set_key(Key::Down, true);
    input.begin_tick();
    let _ = run_col(&mut col_state, &mut input);
    input.set_key(Key::Down, false);
    assert_eq!(col_state.focus(), 1);

    input.set_key(Key::Right, true);
    input.begin_tick();
    let _ = run_col(&mut col_state, &mut input);
    input.set_key(Key::Right, false);
    assert_eq!(col_state.focus(), 2);

    input.set_key(Key::Enter, true);
    input.begin_tick();
    let _ = run_col(&mut col_state, &mut input);
    input.set_key(Key::Enter, false);
    assert_eq!(sub_clicks, [0, 1]);
}

#[test]
fn cross_device_conflict_swap_preserves_target_slot_and_shrink_clears_stale_modals() {
    let style = UiStyle::default();
    let rect = Rect { x: 0, y: 0, w: 200, h: 120 };
    let mut input = Input::default();
    input.bind_ui_defaults();
    input.bind("jump", [Key::Space]);
    input.bind("jump", [PadButton::South]);
    input.bind("dig", [Key::J]);
    input.bind("dig", [PadButton::West]);

    let mut state = MenuState::new();
    // Simulate a dynamic-slot caller (slot 1 for gamepad, slot 0 for keyboard).
    let run_capture = |state: &mut MenuState, input: &mut Input| {
        let slot = if input.device() == voidlith_sim::input::InputDevice::Gamepad { 1 } else { 0 };
        let mut m = Menu::column(rect, &style, state, input);
        m.key_capture("JUMP", "jump", slot)
    };

    // Arm on gamepad (slot 1), press conflicting PadButton::West (bound to dig slot 1).
    input.set_pad_button(PadButton::South, true);
    input.begin_tick();
    assert_eq!(run_capture(&mut state, &mut input), KeyCaptureOutcome::Capturing);
    input.set_pad_button(PadButton::South, false);

    input.set_pad_button(PadButton::West, true);
    input.begin_tick();
    assert!(matches!(run_capture(&mut state, &mut input), KeyCaptureOutcome::Conflict(_)));
    input.set_pad_button(PadButton::West, false);

    // Confirm [SWAP] with keyboard Key::Enter (which flips input.device() to Keyboard / slot 0!).
    // Must still swap the gamepad slot (slot 1), leaving keyboard slot 0 untouched.
    input.set_key(Key::Enter, true);
    input.begin_tick();
    assert!(matches!(run_capture(&mut state, &mut input), KeyCaptureOutcome::Swapped { .. }));
    input.set_key(Key::Enter, false);
    assert_eq!(input.binding_slot("jump", 0), Some(Button::Key(Key::Space)));
    assert_eq!(input.binding_slot("jump", 1), Some(Button::Pad(PadButton::West)));
    assert_eq!(input.binding_slot("dig", 0), Some(Button::Key(Key::J)));
    assert_eq!(input.binding_slot("dig", 1), Some(Button::Pad(PadButton::South)));

    // Stale modal index clearing: open text_field editing on item 1, then shrink menu to 1 item.
    let mut shrink_state = MenuState::new();
    let mut tf = TextField::new();
    input.begin_tick();
    {
        let mut m = Menu::column(rect, &style, &mut shrink_state, &mut input);
        m.button("TOP");
        m.text_field("NAME", &mut tf);
    }
    input.set_key(Key::Down, true);
    input.begin_tick();
    {
        let mut m = Menu::column(rect, &style, &mut shrink_state, &mut input);
        m.button("TOP");
        m.text_field("NAME", &mut tf);
    }
    input.set_key(Key::Down, false);
    input.set_key(Key::Enter, true);
    input.begin_tick();
    {
        let mut m = Menu::column(rect, &style, &mut shrink_state, &mut input);
        m.button("TOP");
        let res = m.text_field("NAME", &mut tf);
        assert!(res.editing);
    }
    input.set_key(Key::Enter, false);
    assert!(shrink_state.is_modal());

    // Now render only 1 item without calling reset(): finish() must clear editing_text(1).
    input.begin_tick();
    {
        let mut m = Menu::column(rect, &style, &mut shrink_state, &mut input);
        m.button("TOP");
    }
    assert!(!shrink_state.is_modal(), "stale modal indices >= item_count must be cleared");
    assert_eq!(shrink_state.focus(), 0);

    // NaN slider guard: snap_slider with NaN min returns 0.0, and NaN -> finite reports changed.
    assert_eq!(voidlith_sim::menu::snap_slider(0.5, f32::NAN, 1.0, 0.1), 0.0);
    let mut slider_state = MenuState::new();
    let mut val = f32::NAN;
    input.set_key(Key::Right, true);
    input.begin_tick();
    let changed = {
        let mut m = Menu::column(rect, &style, &mut slider_state, &mut input);
        m.slider("VOL", &mut val, 0.0, 1.0, 0.1)
    };
    input.set_key(Key::Right, false);
    assert!(changed && val.is_finite(), "stepping a NaN slider must report changed and recover cleanly");
}
