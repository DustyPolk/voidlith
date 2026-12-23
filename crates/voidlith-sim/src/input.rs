//! Keyboard, mouse and gamepad state, sampled once per fixed tick (SPEC.md section 16.1):
//! raw keys, buttons and sticks, named actions and axes bound to them, and `InputLog`, the
//! per-tick input stream saved for a replay. It tells up to `MAX_PLAYERS` players apart by
//! their pads (`Input::player`), beside the merged view where every pad counts as one. It
//! also knows which device the player used last, keyboard or gamepad, and names an action's
//! controls for that device, so that the prompts on screen follow the player from one to
//! the other.
//!
//! Nothing here talks to a device. The window loop feeds keys and the mouse, and
//! `gamepad.rs` (feature `gamepad`) feeds pads, through the `set_*` functions, which tests
//! use too.

use bytemuck::{Pod, Zeroable};
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use crate::types::StackStr;
pub use crate::text_field::TextField;

/// Standard **Menu Kit** navigation action: move focus up (or increase a slider in a row menu).
pub const UI_UP: &str = "ui_up";
/// Standard **Menu Kit** navigation action: move focus down (or decrease a slider in a row menu).
pub const UI_DOWN: &str = "ui_down";
/// Standard **Menu Kit** navigation action: move focus left or decrement the focused control.
pub const UI_LEFT: &str = "ui_left";
/// Standard **Menu Kit** navigation action: move focus right or increment the focused control.
pub const UI_RIGHT: &str = "ui_right";
/// Standard **Menu Kit** confirmation action: activate button, toggle, choice, list item, key capture, or text edit.
pub const UI_ACCEPT: &str = "ui_accept";
/// Standard **Menu Kit** cancel/back action: exit text edit, cancel conflict prompt, or report back to game screen routing.
pub const UI_BACK: &str = "ui_back";

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
enum MouseScreenSource {
    #[default]
    Unset,
    Window,
    Explicit,
}

/// Keys the engine reports. Named by physical position on a US layout.
#[rustfmt::skip]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Key {
    A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9,
    Left, Right, Up, Down,
    Space, Enter, Escape, Tab, Backspace, Shift, Ctrl, Alt,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
    Delete,
    Home,
    End,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MouseButton {
    Left = 120,
    Right = 121,
    Middle = 122,
}

/// The buttons of a gamepad, named by where they are: `South` is A on an Xbox pad, cross
/// on a PlayStation pad and B on a Nintendo pad.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PadButton {
    South = 64,
    East,
    North,
    West,
    /// The left and right shoulder buttons.
    L1,
    R1,
    /// The left and right triggers, as buttons. `PadAxis` has them as amounts.
    L2,
    R2,
    Select,
    Start,
    /// Pressing the left or right stick in.
    LeftStick,
    RightStick,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
}

/// The sticks and triggers of a gamepad, as amounts. A stick axis runs from -1 to 1, with
/// right and **down** positive, as on the screen. A trigger runs from 0 to 1.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PadAxis {
    LeftX,
    LeftY,
    RightX,
    RightY,
    LeftTrigger,
    RightTrigger,
}

/// How many `PadAxis` values there are.
const PAD_AXES: usize = 6;

/// How many players the engine tells apart. Player 0 also has the keyboard and the mouse.
pub const MAX_PLAYERS: usize = 4;

/// Maximum number of concurrent distinct-duration rumble requests kept per player.
const MAX_RUMBLE_SLOTS: usize = 16;

/// Active force-feedback motor intensities for one player, each in `0.0..=1.0`.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Rumble {
    /// Low-frequency (heavy) motor intensity, in `0.0..=1.0`.
    pub strong: f32,
    /// High-frequency (light) motor intensity, in `0.0..=1.0`.
    pub weak: f32,
}

impl Rumble {
    /// Both motors off.
    pub const ZERO: Rumble = Rumble { strong: 0.0, weak: 0.0 };

    /// Are both motors off?
    pub fn is_zero(self) -> bool {
        self.strong == 0.0 && self.weak == 0.0
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq)]
struct RumbleEntry {
    strong: f32,
    weak: f32,
    ticks: u32,
}

impl RumbleEntry {
    const NONE: RumbleEntry = RumbleEntry { strong: 0.0, weak: 0.0, ticks: 0 };
}

fn clamp_motor(v: f32) -> f32 {
    if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
}

/// Pure-CPU, non-deterministic per-player force-feedback queue (`Input::rumble`, SPEC.md
/// section 16.1). Overlapping requests keep the stronger intensity per motor and count down
/// each tick. Zero allocation; never enters `InputFrame`, `InputLog`, or `SimState`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RumbleQueue {
    slots: [[RumbleEntry; MAX_RUMBLE_SLOTS]; MAX_PLAYERS],
}

impl RumbleQueue {
    /// No active rumble for any player.
    pub const NONE: RumbleQueue = RumbleQueue { slots: [[RumbleEntry::NONE; MAX_RUMBLE_SLOTS]; MAX_PLAYERS] };

    /// Queues a rumble request for `player` (`0..MAX_PLAYERS`) lasting `ticks` ticks.
    /// Non-finite (`NaN`) values become `0.0`; intensities clamp to `0.0..=1.0`.
    pub fn push(&mut self, player: usize, strong: f32, weak: f32, ticks: u32) {
        let Some(entries) = self.slots.get_mut(player) else { return };
        let strong = clamp_motor(strong);
        let weak = clamp_motor(weak);
        if ticks == 0 || (strong == 0.0 && weak == 0.0) {
            return;
        }
        if let Some(same) = entries.iter_mut().find(|e| e.ticks == ticks) {
            same.strong = same.strong.max(strong);
            same.weak = same.weak.max(weak);
            return;
        }
        if let Some(empty) = entries.iter_mut().find(|e| e.ticks == 0) {
            *empty = RumbleEntry { strong, weak, ticks };
            return;
        }
        // All slots hold distinct active durations: replace the weakest (tie-break: shortest)
        // when the new request is at least as strong.
        let mut weakest = 0;
        let mut weakest_peak = entries[0].strong.max(entries[0].weak);
        for (i, e) in entries.iter().enumerate().skip(1) {
            let peak = e.strong.max(e.weak);
            if peak < weakest_peak || (peak == weakest_peak && e.ticks < entries[weakest].ticks) {
                weakest = i;
                weakest_peak = peak;
            }
        }
        if strong.max(weak) >= weakest_peak {
            entries[weakest] = RumbleEntry { strong, weak, ticks };
        }
    }

    /// Current combined motor intensities for `player`, taking the stronger active request
    /// per motor. Out-of-range players read `Rumble::ZERO`.
    pub fn levels(&self, player: usize) -> Rumble {
        let Some(entries) = self.slots.get(player) else { return Rumble::ZERO };
        let mut out = Rumble::ZERO;
        for e in entries {
            if e.ticks > 0 {
                out.strong = out.strong.max(e.strong);
                out.weak = out.weak.max(e.weak);
            }
        }
        out
    }

    /// Counts every active rumble down by one tick, clearing entries that reach zero.
    pub fn tick(&mut self) {
        for entries in &mut self.slots {
            for e in entries {
                if e.ticks > 0 {
                    e.ticks -= 1;
                    if e.ticks == 0 {
                        *e = RumbleEntry::NONE;
                    }
                }
            }
        }
    }

    /// Clears every player's active rumble immediately.
    pub fn clear(&mut self) {
        *self = RumbleQueue::NONE;
    }

    /// Clears one player's active rumble immediately.
    pub fn clear_player(&mut self, player: usize) {
        if let Some(entries) = self.slots.get_mut(player) {
            *entries = [RumbleEntry::NONE; MAX_RUMBLE_SLOTS];
        }
    }
}

impl Default for RumbleQueue {
    fn default() -> Self {
        RumbleQueue::NONE
    }
}

/// A stick or trigger pushed past this far counts as using the pad. Further than a worn
/// stick drifts, so that a pad lying on the desk does not take the prompts from the keyboard.
const PAD_IN_USE: f32 = 0.5;

/// What the player is playing with: the device they used last. `Input::device` says which.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum InputDevice {
    /// The keyboard and the mouse.
    #[default]
    Keyboard,
    Gamepad,
}

/// Physical controller button family, used to tailor textual button labels and inline
/// **Rich Text** prompt icons to the controller in the player's hands.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PadFamily {
    /// Xbox / XInput layout (`A`, `B`, `X`, `Y`, `LB`, `RB`, `LT`, `RT`, `VIEW`, `MENU`).
    #[default]
    Xbox = 0,
    /// PlayStation DualShock / DualSense layout (`CROSS`, `CIRCLE`, `SQUARE`, `TRIANGLE`, `L1`..`R2`, `SHARE`, `OPTIONS`, `L3`, `R3`).
    PlayStation = 1,
    /// Nintendo Switch / SNES printed face layout (`B`, `A`, `Y`, `X`, `L`, `R`, `ZL`, `ZR`, `MINUS`, `PLUS`).
    Nintendo = 2,
    /// Neutral positional layout for unrecognized controllers (`SOUTH`, `EAST`, `NORTH`, `WEST`, `L1`..`R2`, `SELECT`, `START`).
    Generic = 3,
}

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

impl PadFamily {
    /// All four pad families in discriminant order.
    pub const ALL: [PadFamily; 4] = [PadFamily::Xbox, PadFamily::PlayStation, PadFamily::Nintendo, PadFamily::Generic];

    /// Classifies a controller from its USB vendor ID (when reported) and device name.
    /// First-party vendor IDs (`0x054C` Sony, `0x057E` Nintendo, `0x045E` Microsoft,
    /// `0x28DE` Valve/Steam Deck) take precedence over generic OS names; multi-platform
    /// third-party controllers (such as 8BitDo) and name-only metadata fall back to
    /// case-insensitive device-name cues, returning `PadFamily::Generic` when unrecognized.
    /// Never allocates.
    pub fn classify(vendor_id: Option<u16>, name: &str) -> PadFamily {
        match vendor_id {
            Some(0x054C) => return PadFamily::PlayStation,
            Some(0x057E) => return PadFamily::Nintendo,
            Some(0x045E | 0x28DE) => return PadFamily::Xbox,
            _ => {}
        }
        // Check explicit brand/console names first so e.g. "Xbox Elite Pro Controller"
        // is classified as Xbox rather than hitting Nintendo's "Pro Controller".
        if ["playstation", "dualshock", "dualsense", "sixaxis", "sony", "ps3", "ps4", "ps5"]
            .iter()
            .any(|k| contains_ascii_ci(name, k))
        {
            return PadFamily::PlayStation;
        }
        if ["xbox", "x-box", "xinput", "x-input", "x360", "steam deck", "steam controller", "microsoft"]
            .iter()
            .any(|k| contains_ascii_ci(name, k))
        {
            return PadFamily::Xbox;
        }
        if [
            "nintendo", "switch", "joy-con", "joycon", "pro controller", "wii", "gamecube", "snes",
            "sn30", "sf30", "nes30", "fc30", "n30", "pro 2", "pro+",
        ]
        .iter()
        .any(|k| contains_ascii_ci(name, k))
        {
            return PadFamily::Nintendo;
        }
        PadFamily::Generic
    }

    /// Lowercase canonical prefix used in button-icon sprite-sheet tags and `{icon:...}` names.
    pub const fn slug(self) -> &'static str {
        match self {
            PadFamily::Xbox => "xbox",
            PadFamily::PlayStation => "playstation",
            PadFamily::Nintendo => "nintendo",
            PadFamily::Generic => "generic",
        }
    }
}

/// Gamepad control slot inside a button-icon sprite sheet (16 buttons + left stick, right
/// stick, and d-pad composites).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PadIcon {
    South = 0,
    East = 1,
    North = 2,
    West = 3,
    L1 = 4,
    R1 = 5,
    L2 = 6,
    R2 = 7,
    Select = 8,
    Start = 9,
    LeftStickClick = 10,
    RightStickClick = 11,
    DPadUp = 12,
    DPadDown = 13,
    DPadLeft = 14,
    DPadRight = 15,
    LeftStick = 16,
    RightStick = 17,
    DPad = 18,
}

impl PadIcon {
    /// Total number of `PadIcon` variants.
    pub const COUNT: usize = 19;

    /// Maps a `PadButton` to its `PadIcon` slot.
    pub const fn from_button(button: PadButton) -> PadIcon {
        match button {
            PadButton::South => PadIcon::South,
            PadButton::East => PadIcon::East,
            PadButton::North => PadIcon::North,
            PadButton::West => PadIcon::West,
            PadButton::L1 => PadIcon::L1,
            PadButton::R1 => PadIcon::R1,
            PadButton::L2 => PadIcon::L2,
            PadButton::R2 => PadIcon::R2,
            PadButton::Select => PadIcon::Select,
            PadButton::Start => PadIcon::Start,
            PadButton::LeftStick => PadIcon::LeftStickClick,
            PadButton::RightStick => PadIcon::RightStickClick,
            PadButton::DPadUp => PadIcon::DPadUp,
            PadButton::DPadDown => PadIcon::DPadDown,
            PadButton::DPadLeft => PadIcon::DPadLeft,
            PadButton::DPadRight => PadIcon::DPadRight,
        }
    }

    /// Maps a `PadAxis` to its `PadIcon` slot (`LeftTrigger`/`RightTrigger` share `L2`/`R2`).
    pub const fn from_axis(axis: PadAxis) -> PadIcon {
        match axis {
            PadAxis::LeftX | PadAxis::LeftY => PadIcon::LeftStick,
            PadAxis::RightX | PadAxis::RightY => PadIcon::RightStick,
            PadAxis::LeftTrigger => PadIcon::L2,
            PadAxis::RightTrigger => PadIcon::R2,
        }
    }

    /// Lowercase canonical control name used after `<family>_` in `{icon:...}` tags.
    pub const fn slug(self) -> &'static str {
        match self {
            PadIcon::South => "south",
            PadIcon::East => "east",
            PadIcon::North => "north",
            PadIcon::West => "west",
            PadIcon::L1 => "l1",
            PadIcon::R1 => "r1",
            PadIcon::L2 => "l2",
            PadIcon::R2 => "r2",
            PadIcon::Select => "select",
            PadIcon::Start => "start",
            PadIcon::LeftStickClick => "ls_click",
            PadIcon::RightStickClick => "rs_click",
            PadIcon::DPadUp => "dpad_up",
            PadIcon::DPadDown => "dpad_down",
            PadIcon::DPadLeft => "dpad_left",
            PadIcon::DPadRight => "dpad_right",
            PadIcon::LeftStick => "ls",
            PadIcon::RightStick => "rs",
            PadIcon::DPad => "dpad",
        }
    }
}

/// Identifies one button-icon slot across pad families, keyboard keys, and mouse buttons.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ButtonIconSlot {
    Pad(PadFamily, PadIcon),
    Key(Key),
    Mouse(MouseButton),
}

impl ButtonIconSlot {
    fn from_id(id: u8, family: PadFamily) -> ButtonIconSlot {
        let idx = id as usize;
        if idx < ALL_KEYS.len() {
            ButtonIconSlot::Key(ALL_KEYS[idx])
        } else if (64..80).contains(&idx) {
            ButtonIconSlot::Pad(family, ALL_PAD_BUTTON_ICONS[idx - 64])
        } else {
            ButtonIconSlot::Mouse(match id {
                120 => MouseButton::Left,
                121 => MouseButton::Right,
                _ => MouseButton::Middle,
            })
        }
    }

    /// Writes the canonical **Rich Text** `{icon:...}` markup for this slot without allocating.
    pub fn write_icon_tag(self, out: &mut impl std::fmt::Write) {
        let _ = out.write_str("{icon:");
        match self {
            ButtonIconSlot::Pad(family, icon) => {
                let _ = out.write_str(family.slug());
                let _ = out.write_str("_");
                let _ = out.write_str(icon.slug());
            }
            ButtonIconSlot::Key(key) => {
                let _ = out.write_str("key_");
                for b in key.label().as_bytes() {
                    let _ = out.write_char(b.to_ascii_lowercase() as char);
                }
            }
            ButtonIconSlot::Mouse(btn) => {
                let _ = out.write_str(match btn {
                    MouseButton::Left => "mouse_left",
                    MouseButton::Right => "mouse_right",
                    MouseButton::Middle => "mouse_middle",
                });
            }
        }
        let _ = out.write_str("}");
    }
}

const ALL_PAD_BUTTON_ICONS: [PadIcon; 16] = [
    PadIcon::South, PadIcon::East, PadIcon::North, PadIcon::West,
    PadIcon::L1, PadIcon::R1, PadIcon::L2, PadIcon::R2,
    PadIcon::Select, PadIcon::Start, PadIcon::LeftStickClick, PadIcon::RightStickClick,
    PadIcon::DPadUp, PadIcon::DPadDown, PadIcon::DPadLeft, PadIcon::DPadRight,
];

/// Result of parsing a sprite-sheet tag name (or `{icon:...}` button icon name).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ButtonIconTag {
    /// Targets one specific pad family, key, or mouse button.
    Slot(ButtonIconSlot),
    /// Family-agnostic pad icon fallback applied to every family without its own override.
    SharedPad(PadIcon),
}

fn parse_positional_pad_icon(name: &str) -> Option<PadIcon> {
    if name.eq_ignore_ascii_case("south") { Some(PadIcon::South) }
    else if name.eq_ignore_ascii_case("east") { Some(PadIcon::East) }
    else if name.eq_ignore_ascii_case("north") { Some(PadIcon::North) }
    else if name.eq_ignore_ascii_case("west") { Some(PadIcon::West) }
    else if name.eq_ignore_ascii_case("l1") { Some(PadIcon::L1) }
    else if name.eq_ignore_ascii_case("r1") { Some(PadIcon::R1) }
    else if name.eq_ignore_ascii_case("l2") { Some(PadIcon::L2) }
    else if name.eq_ignore_ascii_case("r2") { Some(PadIcon::R2) }
    else if name.eq_ignore_ascii_case("select") { Some(PadIcon::Select) }
    else if name.eq_ignore_ascii_case("start") { Some(PadIcon::Start) }
    else if name.eq_ignore_ascii_case("ls_click") || name.eq_ignore_ascii_case("left_stick") || name.eq_ignore_ascii_case("leftstick") || name.eq_ignore_ascii_case("l3") { Some(PadIcon::LeftStickClick) }
    else if name.eq_ignore_ascii_case("rs_click") || name.eq_ignore_ascii_case("right_stick") || name.eq_ignore_ascii_case("rightstick") || name.eq_ignore_ascii_case("r3") { Some(PadIcon::RightStickClick) }
    else if name.eq_ignore_ascii_case("dpad_up") || name.eq_ignore_ascii_case("dpad-up") || name.eq_ignore_ascii_case("dpadup") { Some(PadIcon::DPadUp) }
    else if name.eq_ignore_ascii_case("dpad_down") || name.eq_ignore_ascii_case("dpad-down") || name.eq_ignore_ascii_case("dpaddown") { Some(PadIcon::DPadDown) }
    else if name.eq_ignore_ascii_case("dpad_left") || name.eq_ignore_ascii_case("dpad-left") || name.eq_ignore_ascii_case("dpadleft") { Some(PadIcon::DPadLeft) }
    else if name.eq_ignore_ascii_case("dpad_right") || name.eq_ignore_ascii_case("dpad-right") || name.eq_ignore_ascii_case("dpadright") { Some(PadIcon::DPadRight) }
    else if name.eq_ignore_ascii_case("ls") || name.eq_ignore_ascii_case("lstick") { Some(PadIcon::LeftStick) }
    else if name.eq_ignore_ascii_case("rs") || name.eq_ignore_ascii_case("rstick") { Some(PadIcon::RightStick) }
    else if name.eq_ignore_ascii_case("dpad") { Some(PadIcon::DPad) }
    else { None }
}

fn parse_family_pad_icon(family: PadFamily, name: &str) -> Option<PadIcon> {
    if let Some(icon) = parse_positional_pad_icon(name) {
        return Some(icon);
    }
    match family {
        PadFamily::Xbox => {
            if name.eq_ignore_ascii_case("a") { Some(PadIcon::South) }
            else if name.eq_ignore_ascii_case("b") { Some(PadIcon::East) }
            else if name.eq_ignore_ascii_case("y") { Some(PadIcon::North) }
            else if name.eq_ignore_ascii_case("x") { Some(PadIcon::West) }
            else if name.eq_ignore_ascii_case("lb") { Some(PadIcon::L1) }
            else if name.eq_ignore_ascii_case("rb") { Some(PadIcon::R1) }
            else if name.eq_ignore_ascii_case("lt") { Some(PadIcon::L2) }
            else if name.eq_ignore_ascii_case("rt") { Some(PadIcon::R2) }
            else if name.eq_ignore_ascii_case("view") || name.eq_ignore_ascii_case("back") { Some(PadIcon::Select) }
            else if name.eq_ignore_ascii_case("menu") { Some(PadIcon::Start) }
            else { None }
        }
        PadFamily::PlayStation => {
            if name.eq_ignore_ascii_case("cross") || name.eq_ignore_ascii_case("x") { Some(PadIcon::South) }
            else if name.eq_ignore_ascii_case("circle") || name.eq_ignore_ascii_case("o") { Some(PadIcon::East) }
            else if name.eq_ignore_ascii_case("triangle") { Some(PadIcon::North) }
            else if name.eq_ignore_ascii_case("square") { Some(PadIcon::West) }
            else if name.eq_ignore_ascii_case("share") || name.eq_ignore_ascii_case("create") { Some(PadIcon::Select) }
            else if name.eq_ignore_ascii_case("options") { Some(PadIcon::Start) }
            else { None }
        }
        PadFamily::Nintendo => {
            if name.eq_ignore_ascii_case("b") { Some(PadIcon::South) }
            else if name.eq_ignore_ascii_case("a") { Some(PadIcon::East) }
            else if name.eq_ignore_ascii_case("x") { Some(PadIcon::North) }
            else if name.eq_ignore_ascii_case("y") { Some(PadIcon::West) }
            else if name.eq_ignore_ascii_case("l") { Some(PadIcon::L1) }
            else if name.eq_ignore_ascii_case("r") { Some(PadIcon::R1) }
            else if name.eq_ignore_ascii_case("zl") { Some(PadIcon::L2) }
            else if name.eq_ignore_ascii_case("zr") { Some(PadIcon::R2) }
            else if name.eq_ignore_ascii_case("minus") || name == "-" { Some(PadIcon::Select) }
            else if name.eq_ignore_ascii_case("plus") || name == "+" { Some(PadIcon::Start) }
            else { None }
        }
        PadFamily::Generic => None,
    }
}

/// Parses a button-icon sprite-sheet tag name (ASCII case-insensitive, zero allocations).
///
/// Accepts canonical `<family>_<control>` tags (`xbox_south`, `playstation_l1`, `nintendo_dpad`,
/// `generic_start`), printed-label aliases (`xbox_a`, `ps_cross`, `switch_zl`, `nintendo_b`),
/// separator variants (`_`, `/`, `-`, `.`), shared family-agnostic pad tags (`dpad`, `ls`, `rs`),
/// keyboard tags (`key_space`, `key_esc`), and mouse tags (`mouse_left`/`lmb`, `mouse_right`/`rmb`,
/// `mouse_middle`/`mmb`). Returns `None` for unrelated tags.
pub fn parse_button_icon_tag(tag: &str) -> Option<ButtonIconTag> {
    let tag = tag.trim();
    if tag.is_empty() {
        return None;
    }
    if tag.eq_ignore_ascii_case("lmb") || tag.eq_ignore_ascii_case("mouse_left") || tag.eq_ignore_ascii_case("mouse/left") || tag.eq_ignore_ascii_case("mouse-left") {
        return Some(ButtonIconTag::Slot(ButtonIconSlot::Mouse(MouseButton::Left)));
    }
    if tag.eq_ignore_ascii_case("rmb") || tag.eq_ignore_ascii_case("mouse_right") || tag.eq_ignore_ascii_case("mouse/right") || tag.eq_ignore_ascii_case("mouse-right") {
        return Some(ButtonIconTag::Slot(ButtonIconSlot::Mouse(MouseButton::Right)));
    }
    if tag.eq_ignore_ascii_case("mmb") || tag.eq_ignore_ascii_case("mouse_middle") || tag.eq_ignore_ascii_case("mouse/middle") || tag.eq_ignore_ascii_case("mouse-middle") {
        return Some(ButtonIconTag::Slot(ButtonIconSlot::Mouse(MouseButton::Middle)));
    }
    if let Some(sep) = tag.find(['_', '/', '-', '.']) {
        let (prefix, rest) = (&tag[..sep], &tag[sep + 1..]);
        if !rest.is_empty() {
            if prefix.eq_ignore_ascii_case("key") {
                return Key::from_name(rest).map(|k| ButtonIconTag::Slot(ButtonIconSlot::Key(k)));
            }
            let family = if prefix.eq_ignore_ascii_case("xbox") || prefix.eq_ignore_ascii_case("xb") {
                Some(PadFamily::Xbox)
            } else if prefix.eq_ignore_ascii_case("playstation") || prefix.eq_ignore_ascii_case("ps") || prefix.eq_ignore_ascii_case("sony") {
                Some(PadFamily::PlayStation)
            } else if prefix.eq_ignore_ascii_case("nintendo") || prefix.eq_ignore_ascii_case("switch") || prefix.eq_ignore_ascii_case("nsw") || prefix.eq_ignore_ascii_case("nin") {
                Some(PadFamily::Nintendo)
            } else if prefix.eq_ignore_ascii_case("generic") || prefix.eq_ignore_ascii_case("pad") {
                Some(PadFamily::Generic)
            } else {
                None
            };
            if let Some(family) = family {
                return parse_family_pad_icon(family, rest).map(|icon| ButtonIconTag::Slot(ButtonIconSlot::Pad(family, icon)));
            }
        }
    }
    parse_positional_pad_icon(tag).map(ButtonIconTag::SharedPad)
}

/// Fixed-size bitmask of which controls have registered inline **Rich Text** button icons.
/// `Copy`, 28 bytes, zero heap allocations.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ButtonIconSet {
    pad: [u32; 4],
    keys: u64,
    mouse: u8,
}

impl ButtonIconSet {
    /// No button icons registered: hints render pure textual button labels.
    pub const EMPTY: ButtonIconSet = ButtonIconSet { pad: [0; 4], keys: 0, mouse: 0 };

    /// Builds a `ButtonIconSet` from the recognized button-icon tags in `sheet` (pure CPU).
    pub fn from_sheet(sheet: &crate::assets::SpriteSheet) -> ButtonIconSet {
        let mut set = ButtonIconSet::EMPTY;
        for tag in &sheet.tags {
            if tag.from >= sheet.frames.len() {
                continue;
            }
            match parse_button_icon_tag(&tag.name) {
                Some(ButtonIconTag::SharedPad(icon)) => {
                    for family in PadFamily::ALL {
                        set.insert(ButtonIconSlot::Pad(family, icon));
                    }
                }
                Some(ButtonIconTag::Slot(slot)) => set.insert(slot),
                None => {}
            }
        }
        set
    }

    /// Marks `slot` as having a registered button icon.
    pub fn insert(&mut self, slot: ButtonIconSlot) {
        match slot {
            ButtonIconSlot::Pad(family, icon) => self.pad[family as usize] |= 1u32 << (icon as u32),
            ButtonIconSlot::Key(key) => self.keys |= 1u64 << (key as u32),
            ButtonIconSlot::Mouse(btn) => self.mouse |= 1u8 << (btn as u8 - MouseButton::Left as u8),
        }
    }

    /// Whether `slot` has a registered button icon.
    pub fn contains(&self, slot: ButtonIconSlot) -> bool {
        match slot {
            ButtonIconSlot::Pad(family, icon) => (self.pad[family as usize] >> (icon as u32)) & 1 != 0,
            ButtonIconSlot::Key(key) => (self.keys >> (key as u32)) & 1 != 0,
            ButtonIconSlot::Mouse(btn) => (self.mouse >> (btn as u8 - MouseButton::Left as u8)) & 1 != 0,
        }
    }

    /// True when no button icons are registered.
    pub fn is_empty(&self) -> bool {
        self.pad == [0; 4] && self.keys == 0 && self.mouse == 0
    }

    /// Number of registered button icon slots across all pad families, keys, and mouse buttons.
    pub fn count(&self) -> usize {
        self.pad.iter().map(|m| m.count_ones() as usize).sum::<usize>()
            + self.keys.count_ones() as usize
            + self.mouse.count_ones() as usize
    }
}

/// What a prompt shows for an action: the name of one key or button, or the names of the
/// two that make an axis. Shown with `{}` it reads `SPACE`, `A/D`, or `DPAD` for an axis on
/// the d-pad.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Label {
    One(&'static str),
    Pair(&'static str, &'static str),
}

impl std::fmt::Display for Label {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Label::One(name) => f.write_str(name),
            Label::Pair(negative, positive) => write!(f, "{negative}/{positive}"),
        }
    }
}

/// Every `Key` in discriminant order, matching `KEY_LABELS`.
#[rustfmt::skip]
const ALL_KEYS: [Key; 63] = [
    Key::A, Key::B, Key::C, Key::D, Key::E, Key::F, Key::G, Key::H, Key::I, Key::J, Key::K, Key::L, Key::M,
    Key::N, Key::O, Key::P, Key::Q, Key::R, Key::S, Key::T, Key::U, Key::V, Key::W, Key::X, Key::Y, Key::Z,
    Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9,
    Key::Left, Key::Right, Key::Up, Key::Down,
    Key::Space, Key::Enter, Key::Escape, Key::Tab, Key::Backspace, Key::Shift, Key::Ctrl, Key::Alt,
    Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12,
    Key::Delete, Key::Home, Key::End,
];

/// Key names in `Key` order, in upper case for the built-in font.
#[rustfmt::skip]
const KEY_LABELS: [&str; 63] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
    "LEFT", "RIGHT", "UP", "DOWN",
    "SPACE", "ENTER", "ESC", "TAB", "BACKSPACE", "SHIFT", "CTRL", "ALT",
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
    "DELETE", "HOME", "END",
];

/// Pad button names in `PadButton` order, per `PadFamily`.
#[rustfmt::skip]
const PAD_LABELS_BY_FAMILY: [[&str; 16]; 4] = [
    // Xbox
    [
        "A", "B", "Y", "X", "LB", "RB", "LT", "RT", "VIEW", "MENU", "LS CLICK", "RS CLICK",
        "DPAD UP", "DPAD DOWN", "DPAD LEFT", "DPAD RIGHT",
    ],
    // PlayStation
    [
        "CROSS", "CIRCLE", "TRIANGLE", "SQUARE", "L1", "R1", "L2", "R2", "SHARE", "OPTIONS", "L3", "R3",
        "DPAD UP", "DPAD DOWN", "DPAD LEFT", "DPAD RIGHT",
    ],
    // Nintendo
    [
        "B", "A", "X", "Y", "L", "R", "ZL", "ZR", "MINUS", "PLUS", "LS CLICK", "RS CLICK",
        "DPAD UP", "DPAD DOWN", "DPAD LEFT", "DPAD RIGHT",
    ],
    // Generic
    [
        "SOUTH", "EAST", "NORTH", "WEST", "L1", "R1", "L2", "R2", "SELECT", "START", "L3", "R3",
        "DPAD UP", "DPAD DOWN", "DPAD LEFT", "DPAD RIGHT",
    ],
];

const MOUSE_LABELS: [&str; 3] = ["LMB", "RMB", "MMB"];

impl Key {
    /// Total number of `Key` variants.
    pub const COUNT: usize = ALL_KEYS.len();

    /// The key's name in a prompt: `SPACE`, `J`, `F1`, `ESC`.
    pub fn label(self) -> &'static str {
        KEY_LABELS[self as usize]
    }

    /// Resolves a key by name, ASCII case-insensitively: `"a"`..`"z"`, `"0"`..`"9"`,
    /// `"left"`, `"right"`, `"up"`, `"down"`, `"space"`, `"enter"`, `"escape"` / `"esc"`,
    /// `"tab"`, `"backspace"`, `"shift"`, `"ctrl"`, `"alt"`, `"f1"`..`"f12"`, `"delete"`,
    /// `"home"` and `"end"`.
    pub fn from_name(name: &str) -> Option<Key> {
        if let [c] = name.as_bytes() {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() {
                return Some(ALL_KEYS[(c - b'a') as usize]);
            }
            if c.is_ascii_digit() {
                return Some(ALL_KEYS[26 + (c - b'0') as usize]);
            }
            return None;
        }
        if name.eq_ignore_ascii_case("escape") {
            return Some(Key::Escape);
        }
        (36..KEY_LABELS.len()).find(|&i| KEY_LABELS[i].eq_ignore_ascii_case(name)).map(|i| ALL_KEYS[i])
    }
}

impl MouseButton {
    /// `LMB`, `RMB` or `MMB`.
    pub fn label(self) -> &'static str {
        MOUSE_LABELS[self as usize - MouseButton::Left as usize]
    }
}

impl PadButton {
    /// The button's name in a prompt, as an Xbox pad has it: `South` is `A`, `West` is `X`,
    /// `L1` is `LB`, `R2` is `RT`, `Select` is `VIEW` and `Start` is `MENU`.
    pub fn label(self) -> &'static str {
        self.label_for(PadFamily::Xbox)
    }

    /// The button's name in a prompt for `family`: `CROSS`/`CIRCLE` on PlayStation,
    /// `B`/`A`/`Y`/`X` on Nintendo, `A`/`B`/`X`/`Y` on Xbox, and neutral names on Generic.
    pub fn label_for(self, family: PadFamily) -> &'static str {
        PAD_LABELS_BY_FAMILY[family as usize][self as usize - PadButton::South as usize]
    }
}

impl PadAxis {
    /// The stick or trigger's name in a prompt, as an Xbox pad has it: `LS`, `RS`, `LT`, `RT`.
    pub fn label(self) -> &'static str {
        self.label_for(PadFamily::Xbox)
    }

    /// The stick or trigger's name in a prompt for `family` (`LT`/`RT` on Xbox, `L2`/`R2` on
    /// PlayStation and Generic, `ZL`/`ZR` on Nintendo; `LS`/`RS` for sticks).
    pub fn label_for(self, family: PadFamily) -> &'static str {
        match self {
            PadAxis::LeftX | PadAxis::LeftY => "LS",
            PadAxis::RightX | PadAxis::RightY => "RS",
            PadAxis::LeftTrigger => match family {
                PadFamily::Xbox => "LT",
                PadFamily::PlayStation | PadFamily::Generic => "L2",
                PadFamily::Nintendo => "ZL",
            },
            PadAxis::RightTrigger => match family {
                PadFamily::Xbox => "RT",
                PadFamily::PlayStation | PadFamily::Generic => "R2",
                PadFamily::Nintendo => "ZR",
            },
        }
    }
}

/// The bit in `Bits` that says the window lost focus: a release with no button. It is one
/// of the numbers no key, pad button or mouse button has, so it travels in an `InputFrame`
/// with the releases it explains.
const FOCUS_LOST: u8 = 127;

/// Is this button number one of a pad's?
fn is_pad(id: u8) -> bool {
    (PadButton::South as u8..=PadButton::DPadRight as u8).contains(&id)
}

const _: () = assert!(PadButton::South as u32 == u64::BITS && PadButton::DPadRight as u32 - PadButton::South as u32 == u16::BITS - 1);

fn pad_bit(id: u8) -> u16 {
    1 << (id - PadButton::South as u8)
}

/// Is this button number one of the d-pad's?
fn is_dpad(id: u8) -> bool {
    (PadButton::DPadUp as u8..=PadButton::DPadRight as u8).contains(&id)
}

/// The name of a key, mouse button or pad button by its number in `Bits`, using `family` for pad buttons.
fn label_of_for(id: u8, family: PadFamily) -> &'static str {
    let id = id as usize;
    if id < KEY_LABELS.len() {
        KEY_LABELS[id]
    } else if (64..80).contains(&id) {
        PAD_LABELS_BY_FAMILY[family as usize][id - 64]
    } else {
        MOUSE_LABELS[id - MouseButton::Left as usize]
    }
}

/// Converts a bit number in `Bits` back into a physical [`Button`], ignoring non-button
/// sentinels such as `FOCUS_LOST`.
fn button_of(id: u8) -> Option<Button> {
    let idx = id as usize;
    if idx < ALL_KEYS.len() {
        Some(Button::Key(ALL_KEYS[idx]))
    } else if is_pad(id) {
        Some(Button::Pad(ALL_PAD_BUTTONS[(id - PadButton::South as u8) as usize]))
    } else if id == MouseButton::Left as u8 {
        Some(Button::Mouse(MouseButton::Left))
    } else if id == MouseButton::Right as u8 {
        Some(Button::Mouse(MouseButton::Right))
    } else if id == MouseButton::Middle as u8 {
        Some(Button::Mouse(MouseButton::Middle))
    } else {
        None
    }
}

/// Something physical that an action can be bound to.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Key(Key),
    Mouse(MouseButton),
    Pad(PadButton),
}

impl From<PadButton> for Button {
    fn from(b: PadButton) -> Button {
        Button::Pad(b)
    }
}

impl From<Key> for Button {
    fn from(k: Key) -> Button {
        Button::Key(k)
    }
}

impl From<MouseButton> for Button {
    fn from(b: MouseButton) -> Button {
        Button::Mouse(b)
    }
}

impl Button {
    /// Keys, mouse buttons and pad buttons share one numbering: the bit each has in `Bits`.
    /// Keys are 0 to 62, pad buttons 64 to 79, mouse buttons 120 to 122.
    fn id(self) -> u8 {
        match self {
            Button::Key(k) => k as u8,
            Button::Mouse(b) => b as u8,
            Button::Pad(b) => b as u8,
        }
    }

    /// Its name in a prompt: `Key::label`, `MouseButton::label` or `PadButton::label`.
    pub fn label(self) -> &'static str {
        self.label_for(PadFamily::Xbox)
    }

    /// Its name in a prompt, tailoring pad buttons to `family`.
    pub fn label_for(self, family: PadFamily) -> &'static str {
        label_of_for(self.id(), family)
    }

    /// Canonical lowercase token for persisting bindings in **Player Prefs**
    /// (for example `"key:space"`, `"mouse:left"`, `"pad:south"`).
    pub fn to_pref_token(self) -> &'static str {
        match self {
            Button::Key(k) => KEY_PREF_TOKENS[k as usize],
            Button::Mouse(MouseButton::Left) => "mouse:left",
            Button::Mouse(MouseButton::Right) => "mouse:right",
            Button::Mouse(MouseButton::Middle) => "mouse:middle",
            Button::Pad(b) => PAD_PREF_TOKENS[b as usize - PadButton::South as usize],
        }
    }

    /// Parses a **Player Prefs** binding token (ASCII case-insensitive), such as
    /// `"key:space"`, `"mouse:left"`, or `"pad:south"`.
    pub fn from_pref_token(token: &str) -> Option<Button> {
        let (kind, name) = token.trim().split_once(':')?;
        if kind.eq_ignore_ascii_case("key") {
            Key::from_name(name).map(Button::Key)
        } else if kind.eq_ignore_ascii_case("mouse") {
            if name.eq_ignore_ascii_case("left") {
                Some(Button::Mouse(MouseButton::Left))
            } else if name.eq_ignore_ascii_case("right") {
                Some(Button::Mouse(MouseButton::Right))
            } else if name.eq_ignore_ascii_case("middle") {
                Some(Button::Mouse(MouseButton::Middle))
            } else {
                None
            }
        } else if kind.eq_ignore_ascii_case("pad") {
            let idx = PAD_PREF_NAMES.iter().position(|n| n.eq_ignore_ascii_case(name))?;
            Some(Button::Pad(ALL_PAD_BUTTONS[idx]))
        } else {
            None
        }
    }
}

#[rustfmt::skip]
const KEY_PREF_TOKENS: [&str; 63] = [
    "key:a", "key:b", "key:c", "key:d", "key:e", "key:f", "key:g", "key:h", "key:i", "key:j", "key:k", "key:l", "key:m",
    "key:n", "key:o", "key:p", "key:q", "key:r", "key:s", "key:t", "key:u", "key:v", "key:w", "key:x", "key:y", "key:z",
    "key:0", "key:1", "key:2", "key:3", "key:4", "key:5", "key:6", "key:7", "key:8", "key:9",
    "key:left", "key:right", "key:up", "key:down",
    "key:space", "key:enter", "key:escape", "key:tab", "key:backspace", "key:shift", "key:ctrl", "key:alt",
    "key:f1", "key:f2", "key:f3", "key:f4", "key:f5", "key:f6", "key:f7", "key:f8", "key:f9", "key:f10", "key:f11", "key:f12",
    "key:delete", "key:home", "key:end",
];

const _: () = assert!(KEY_PREF_TOKENS.len() == ALL_KEYS.len() && KEY_LABELS.len() == ALL_KEYS.len());

#[rustfmt::skip]
const ALL_PAD_BUTTONS: [PadButton; 16] = [
    PadButton::South, PadButton::East, PadButton::North, PadButton::West,
    PadButton::L1, PadButton::R1, PadButton::L2, PadButton::R2,
    PadButton::Select, PadButton::Start, PadButton::LeftStick, PadButton::RightStick,
    PadButton::DPadUp, PadButton::DPadDown, PadButton::DPadLeft, PadButton::DPadRight,
];

#[rustfmt::skip]
const PAD_PREF_NAMES: [&str; 16] = [
    "south", "east", "north", "west", "l1", "r1", "l2", "r2",
    "select", "start", "left_stick", "right_stick",
    "dpad_up", "dpad_down", "dpad_left", "dpad_right",
];

#[rustfmt::skip]
const PAD_PREF_TOKENS: [&str; 16] = [
    "pad:south", "pad:east", "pad:north", "pad:west", "pad:l1", "pad:r1", "pad:l2", "pad:r2",
    "pad:select", "pad:start", "pad:left_stick", "pad:right_stick",
    "pad:dpad_up", "pad:dpad_down", "pad:dpad_left", "pad:dpad_right",
];

/// Conflict reported by [`Input::rebind`] when another action or binding slot already
/// holds the requested physical button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebindConflict {
    /// Name of the action that currently holds `button`.
    pub action: String,
    /// Zero-based button slot index within `action` that currently holds `button`.
    pub slot: usize,
    /// The physical button that caused the conflict.
    pub button: Button,
}

impl std::fmt::Display for RebindConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is already bound to '{}' (slot {})", self.button.label(), self.action, self.slot)
    }
}

/// Internal state machine for [`Input::capture`]. Zero-allocation, `Copy`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
enum CaptureState {
    #[default]
    Idle,
    Armed,
    Pending(Button),
    Ready(Button),
}

/// A name the game gives to something the player does, and what it is bound to.
struct Action {
    name: String,
    /// Any of these held means the action is held.
    buttons: Vec<u8>,
    /// Default buttons registered via `bind`, restored by `reset_binding` / `reset_bindings`.
    default_buttons: Vec<u8>,
    /// Pairs of (negative, positive) for an axis.
    axes: Vec<(u8, u8)>,
    /// Sticks and triggers whose amount is added to the axis.
    pad_axes: Vec<PadAxis>,
}

#[derive(Copy, Clone, Default)]
struct Bits([u64; 2]);

impl Bits {
    fn get(&self, i: u8) -> bool {
        self.0[(i >> 6) as usize & 1] >> (i & 63) & 1 == 1
    }
    fn set(&mut self, i: u8, on: bool) {
        let (w, b) = ((i >> 6) as usize & 1, 1u64 << (i & 63));
        if on { self.0[w] |= b } else { self.0[w] &= !b }
    }
    fn or(self, o: Bits) -> Bits {
        Bits([self.0[0] | o.0[0], self.0[1] | o.0[1]])
    }
    fn pad(self) -> u16 {
        self.0[1] as u16
    }
    fn with_pad(self, pad: u16) -> Bits {
        Bits([self.0[0], self.0[1] & !0xFFFF | pad as u64])
    }
    fn and(self, o: Bits) -> Bits {
        Bits([self.0[0] & o.0[0], self.0[1] & o.0[1]])
    }
    fn minus(self, o: Bits) -> Bits {
        Bits([self.0[0] & !o.0[0], self.0[1] & !o.0[1]])
    }
    #[cfg(feature = "debug-overlay")]
    fn is_empty(self) -> bool {
        self.0 == [0; 2]
    }
}

#[derive(Copy, Clone)]
struct View {
    down: Bits,
    pressed: Bits,
    released: Bits,
    axes: [f32; PAD_AXES],
}

impl View {
    const NONE: View = View { down: Bits([0; 2]), pressed: Bits([0; 2]), released: Bits([0; 2]), axes: [0.0; PAD_AXES] };

    fn down(&self, a: &Action) -> bool {
        a.buttons.iter().any(|&b| self.down.get(b)) || self.axis_of(a) != 0.0
    }

    fn pressed(&self, a: &Action) -> bool {
        a.buttons.iter().any(|&b| self.pressed.get(b)) || a.axes.iter().any(|&(n, p)| self.pressed.get(n) || self.pressed.get(p))
    }

    fn released(&self, a: &Action) -> bool {
        a.buttons.iter().any(|&b| self.released.get(b)) || a.axes.iter().any(|&(n, p)| self.released.get(n) || self.released.get(p))
    }

    fn value(&self, a: &Action) -> f32 {
        if a.axes.is_empty() && a.pad_axes.is_empty() { a.buttons.iter().any(|&b| self.down.get(b)) as i32 as f32 } else { self.axis_of(a) }
    }

    fn axis_of(&self, a: &Action) -> f32 {
        let keys: i32 = a.axes.iter().map(|&(n, p)| self.down.get(p) as i32 - self.down.get(n) as i32).sum();
        let sticks: f32 = a.pad_axes.iter().map(|&axis| self.axes[axis as usize]).sum();
        (keys as f32 + sticks).clamp(-1.0, 1.0)
    }

    fn with_pad(mut self, pad: &PadState) -> View {
        self.down = self.down.with_pad(pad.down);
        self.pressed = self.pressed.with_pad(pad.pressed);
        self.released = self.released.with_pad(pad.released);
        self.axes = pad.axes;
        self
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
struct PadState {
    down: u16,
    pressed: u16,
    released: u16,
    _spare: u16,
    axes: [f32; PAD_AXES],
}

impl PadState {
    const NONE: PadState = PadState { down: 0, pressed: 0, released: 0, _spare: 0, axes: [0.0; PAD_AXES] };
}

#[derive(Copy, Clone)]
struct LivePlayer {
    raw: u16,
    press_latch: u16,
    release_latch: u16,
    raw_axes: [f32; PAD_AXES],
}

impl LivePlayer {
    const NONE: LivePlayer = LivePlayer { raw: 0, press_latch: 0, release_latch: 0, raw_axes: [0.0; PAD_AXES] };

    fn set(&mut self, bit: u16, down: bool) -> bool {
        let was = self.raw & bit != 0;
        if down && !was {
            self.press_latch |= bit;
        }
        if !down && was {
            self.release_latch |= bit;
        }
        self.raw = if down { self.raw | bit } else { self.raw & !bit };
        down && !was
    }

    fn latch(&mut self, withheld: u16) -> PadState {
        let pressed = self.press_latch & !withheld;
        let released = self.release_latch & !withheld;
        (self.press_latch, self.release_latch) = (0, 0);
        PadState { down: self.raw & !withheld | pressed, pressed, released, _spare: 0, axes: self.raw_axes }
    }
}

#[repr(transparent)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
struct Seats(u32);

impl Seats {
    const SEATED: u32 = 0x0000_000F;
    const JOINED: u32 = 0x0000_0F00;
    const LEFT: u32 = 0x000F_0000;
    const KNOWN: u32 = Seats::SEATED | Seats::JOINED | Seats::LEFT;

    fn known(self) -> Seats {
        Seats(self.0 & Seats::KNOWN)
    }

    fn seated(self, n: usize) -> bool {
        n < MAX_PLAYERS && self.0 >> n & 1 == 1
    }
    fn joined(self, n: usize) -> bool {
        n < MAX_PLAYERS && self.0 >> (8 + n) & 1 == 1
    }
    fn left(self, n: usize) -> bool {
        n < MAX_PLAYERS && self.0 >> (16 + n) & 1 == 1
    }

    fn seat(&mut self, n: usize) {
        if !self.seated(n) {
            self.0 |= 1 << n | 1 << (8 + n);
        }
    }

    fn unseat(&mut self, n: usize) {
        if self.seated(n) {
            self.0 = self.0 & !(1 << n) | 1 << (16 + n);
        }
    }

    fn latch(&mut self) -> Seats {
        let tick = *self;
        self.0 &= Seats::SEATED;
        tick
    }
}

/// Input as the game sees it during one `update`. `pressed` and `released` are true for exactly one tick.
pub struct Input {
    raw: Bits,
    merged: View,
    press_latch: Bits,
    release_latch: Bits,
    /// Presses since the last displayed frame, for the engine's hotkeys and the tuning panel.
    /// Ticks consume `press_latch`, and none run while paused; this one only `end_frame` clears.
    frame_press: Bits,
    held_at_presses: [Bits; 128],
    queued: Vec<(Key, bool)>,
    /// Mouse position in window pixels.
    pub mouse_window: Vec2,
    /// Mouse position in world pixels.
    pub mouse_world: Vec2,
    raw_mouse_screen: Vec2,
    mouse_screen: Vec2,
    mouse_screen_source: MouseScreenSource,
    raw_axes: [f32; PAD_AXES],
    players: [LivePlayer; MAX_PLAYERS],
    pads: [PadState; MAX_PLAYERS],
    seat_latch: Seats,
    seats: Seats,
    actions: Vec<Action>,
    /// The device used last. Live, not per tick, and not in an `InputFrame`.
    device: InputDevice,
    /// Physical button family of each player's pad. Live presentation metadata, not in `InputFrame`.
    pad_families: [PadFamily; MAX_PLAYERS],
    /// Player slot that last drove pad input, used for merged prompts (`Input::label`, `Input::hint`).
    last_pad_player: u8,
    /// Bitmask of controls that have registered inline **Rich Text** button icons.
    button_icons: ButtonIconSet,
    /// Non-deterministic per-player force-feedback queue. Never enters `InputFrame` or `InputLog`.
    rumble: RumbleQueue,
    /// True while the current tick came from a replayed `InputFrame` (`set_frame`).
    replaying: bool,
    withheld: Bits,
    /// One-shot button capture state for control rebinding (`Input::capture`).
    capture: CaptureState,
    /// The input of the last ticks played, for `track`. `None` until `keep_history`.
    history: Option<Box<FrameRing>>,
    /// The live input, put aside while an echo's behaviour reads its track (`read_as`).
    aside: Option<InputFrame>,
    /// Live `tick_text`, put aside alongside `aside` while an echo reads its track.
    aside_text: String,
    /// Committed UTF-8 text typed since the last tick, latched into `tick_text` on `begin_tick`.
    text_latch: String,
    /// Committed UTF-8 text typed in this tick (`Input::text`), replayed from `InputLog`.
    tick_text: String,
    /// Live IME pre-edit composition text (`Input::composing`). Not latched and not in `InputLog`.
    composing: String,
    /// Validated UTF-8 byte-offset cursor/selection range within `composing`.
    composing_cursor: Option<(usize, usize)>,
    #[cfg(feature = "debug-overlay")]
    cursor_inside: bool,
    #[cfg(feature = "debug-overlay")]
    wheel: f32,
    #[cfg(feature = "debug-overlay")]
    typed: StackStr<16>,
}

impl Input {
    /// Nothing held, nothing bound, the keyboard in use.
    #[doc(hidden)]
    pub const NONE: Input = Input {
        raw: Bits([0; 2]),
        merged: View::NONE,
        press_latch: Bits([0; 2]),
        release_latch: Bits([0; 2]),
        frame_press: Bits([0; 2]),
        held_at_presses: [Bits([0; 2]); 128],
        queued: Vec::new(),
        mouse_window: Vec2::ZERO,
        mouse_world: Vec2::ZERO,
        raw_mouse_screen: Vec2::ZERO,
        mouse_screen: Vec2::ZERO,
        mouse_screen_source: MouseScreenSource::Unset,
        raw_axes: [0.0; PAD_AXES],
        players: [LivePlayer::NONE; MAX_PLAYERS],
        pads: [PadState::NONE; MAX_PLAYERS],
        seat_latch: Seats(0),
        seats: Seats(0),
        actions: Vec::new(),
        device: InputDevice::Keyboard,
        pad_families: [PadFamily::Xbox; MAX_PLAYERS],
        last_pad_player: 0,
        button_icons: ButtonIconSet::EMPTY,
        rumble: RumbleQueue::NONE,
        replaying: false,
        withheld: Bits([0; 2]),
        capture: CaptureState::Idle,
        history: None,
        aside: None,
        aside_text: String::new(),
        text_latch: String::new(),
        tick_text: String::new(),
        composing: String::new(),
        composing_cursor: None,
        #[cfg(feature = "debug-overlay")]
        cursor_inside: true,
        #[cfg(feature = "debug-overlay")]
        wheel: 0.0,
        #[cfg(feature = "debug-overlay")]
        typed: StackStr::new(),
    };
}

impl Default for Input {
    fn default() -> Input {
        Input::NONE
    }
}

/// Everything a game can read from `Input` during one tick: which keys and buttons are
/// held, which went down or up this tick, where the mouse is, how far the sticks and
/// triggers of a pad are pushed, and each player's own pad and seat. 232 bytes of plain
/// data. An `InputLog` is a list of these.
///
/// The first 88 bytes are the merged view, where every pad counts as one. The layout is the
/// layout of an `InputLog` file.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct InputFrame {
    down: [u64; 2],
    pressed: [u64; 2],
    released: [u64; 2],
    mouse_window: [f32; 2],
    mouse_world: [f32; 2],
    pad_axes: [f32; PAD_AXES],
    mouse_screen: [f32; 2],
    seats: Seats,
    _spare: u32,
    players: [PadState; MAX_PLAYERS],
}

const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<PadState>() == 32 && size_of::<InputFrame>() == 232);
    assert!(offset_of!(InputFrame, pad_axes) == 64 && offset_of!(InputFrame, mouse_screen) == 88);
    assert!(offset_of!(InputFrame, seats) == 96 && offset_of!(InputFrame, players) == 104);
};

/// World Save DTO for one player's pad in an [`InputFrameSave`].
#[cfg(feature = "save")]
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PadStateSave {
    pub down: u16,
    pub pressed: u16,
    pub released: u16,
    pub axes: [f32; 6],
}

/// World Save DTO for one recorded [`InputFrame`]. The screen mouse, the seats and the
/// players came with format 7: a save without them reads them as zero, and they are not
/// written while zero.
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InputFrameSave {
    pub down: [u64; 2],
    pub pressed: [u64; 2],
    pub released: [u64; 2],
    pub mouse_window: [f32; 2],
    pub mouse_world: [f32; 2],
    pub pad_axes: [f32; 6],
    #[serde(default, skip_serializing_if = "is_zero_point")]
    pub mouse_screen: [f32; 2],
    #[serde(default, skip_serializing_if = "is_zero")]
    pub seats: u32,
    #[serde(default, skip_serializing_if = "no_pads")]
    pub players: [PadStateSave; MAX_PLAYERS],
}

// By bits: a `-0.0` left out would come back as `0.0`, and an echo's state hash reads the bytes.
#[cfg(feature = "save")]
fn is_zero_point(p: &[f32; 2]) -> bool {
    p.iter().all(|c| c.to_bits() == 0)
}

#[cfg(feature = "save")]
fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[cfg(feature = "save")]
fn no_pads(pads: &[PadStateSave; MAX_PLAYERS]) -> bool {
    pads.iter().all(|p| p.down | p.pressed | p.released == 0 && p.axes.iter().all(|a| a.to_bits() == 0))
}

/// World Save DTO for an [`InputTrack`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InputTrackSave {
    pub frames: Vec<InputFrameSave>,
    pub looped: bool,
}

/// World Save DTO for [`Input`]'s echo history ring (`Input::keep_history`).
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InputHistorySave {
    pub capacity: usize,
    pub oldest: u64,
    pub next: u64,
    pub frames: Vec<InputFrameSave>,
}

#[cfg(feature = "save")]
impl InputHistorySave {
    /// Approximate in-memory footprint in bytes.
    pub fn approx_bytes(&self) -> usize {
        self.frames.len() * std::mem::size_of::<InputFrameSave>()
    }
}

impl InputFrame {
    /// Converts this input frame into its World Save representation.
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> InputFrameSave {
        InputFrameSave {
            down: self.down,
            pressed: self.pressed,
            released: self.released,
            mouse_window: self.mouse_window,
            mouse_world: self.mouse_world,
            pad_axes: self.pad_axes,
            mouse_screen: self.mouse_screen,
            seats: self.seats.0,
            players: self.players.map(|p| PadStateSave { down: p.down, pressed: p.pressed, released: p.released, axes: p.axes }),
        }
    }

    /// Reconstructs an [`InputFrame`] from its World Save representation. Seat bits this
    /// engine gives no meaning to are dropped.
    #[cfg(feature = "save")]
    pub fn from_save(save: &InputFrameSave) -> InputFrame {
        InputFrame {
            down: save.down,
            pressed: save.pressed,
            released: save.released,
            mouse_window: save.mouse_window,
            mouse_world: save.mouse_world,
            pad_axes: save.pad_axes,
            mouse_screen: save.mouse_screen,
            seats: Seats(save.seats).known(),
            _spare: 0,
            players: save.players.map(|p| PadState { down: p.down, pressed: p.pressed, released: p.released, _spare: 0, axes: p.axes }),
        }
    }

    /// Does player `n` hold the button on its own pad? False for a player of `MAX_PLAYERS` or more.
    pub fn player_down(&self, n: usize, b: PadButton) -> bool {
        self.players.get(n).is_some_and(|p| p.down & pad_bit(b as u8) != 0)
    }

    /// How far player `n`'s own stick or trigger is pushed. 0 for a player of `MAX_PLAYERS` or more.
    pub fn player_axis(&self, n: usize, a: PadAxis) -> f32 {
        self.players.get(n).map_or(0.0, |p| p.axes[a as usize])
    }

    /// Does player `n` have a seat?
    pub fn seated(&self, n: usize) -> bool {
        self.seats.seated(n)
    }

    /// The cursor in virtual screen pixels.
    pub fn mouse_screen(&self) -> Vec2 {
        self.mouse_screen.into()
    }

    fn only_known_bits(&self) -> bool {
        self._spare == 0 && self.seats == self.seats.known() && self.players.iter().all(|p| p._spare == 0)
    }

    fn known(mut self) -> InputFrame {
        self._spare = 0;
        self.seats = self.seats.known();
        for p in &mut self.players {
            p._spare = 0;
        }
        self
    }

    pub fn pad_down(&self, b: PadButton) -> bool {
        Bits(self.down).get(b as u8)
    }
    pub fn pad_axis(&self, a: PadAxis) -> f32 {
        self.pad_axes[a as usize]
    }
    pub fn key_down(&self, k: Key) -> bool {
        Bits(self.down).get(k as u8)
    }
    pub fn key_pressed(&self, k: Key) -> bool {
        Bits(self.pressed).get(k as u8)
    }
    pub fn mouse_down(&self, b: MouseButton) -> bool {
        Bits(self.down).get(b as u8)
    }
    /// Mouse position in world pixels.
    pub fn mouse_world(&self) -> Vec2 {
        self.mouse_world.into()
    }
}

impl Input {
    /// Binds keys or mouse buttons to a named action, in addition to what it is bound to
    /// already: `input.bind("jump", [Key::Space, Key::Up])`. The action is held while any
    /// of them is. Call it in the boot closure; it allocates.
    pub fn bind<B: Into<Button>>(&mut self, action: &str, buttons: impl IntoIterator<Item = B>) {
        let a = self.action_mut(action);
        for b in buttons {
            let id = b.into().id();
            if !a.buttons.contains(&id) {
                a.buttons.push(id);
            }
            if !a.default_buttons.contains(&id) {
                a.default_buttons.push(id);
            }
        }
    }

    /// Registers default keyboard and gamepad bindings for the six standard **Menu Kit**
    /// UI actions (`ui_up`, `ui_down`, `ui_left`, `ui_right`, `ui_accept`, `ui_back`) if
    /// they are not already bound. **Menu Kit** already falls back to these defaults when
    /// unbound (avoiding conflicts with gameplay bindings); call this in the boot closure
    /// if your game wants to read `input.pressed("ui_accept")` or show `{ui_accept}` hints.
    pub fn bind_ui_defaults(&mut self) {
        if !self.has_action(UI_UP) {
            self.bind(UI_UP, [Button::Key(Key::Up), Button::Key(Key::W), Button::Pad(PadButton::DPadUp)]);
        }
        if !self.has_action(UI_DOWN) {
            self.bind(UI_DOWN, [Button::Key(Key::Down), Button::Key(Key::S), Button::Pad(PadButton::DPadDown)]);
        }
        if !self.has_action(UI_LEFT) {
            self.bind(UI_LEFT, [Button::Key(Key::Left), Button::Key(Key::A), Button::Pad(PadButton::DPadLeft)]);
        }
        if !self.has_action(UI_RIGHT) {
            self.bind(UI_RIGHT, [Button::Key(Key::Right), Button::Key(Key::D), Button::Pad(PadButton::DPadRight)]);
        }
        if !self.has_action(UI_ACCEPT) {
            self.bind(UI_ACCEPT, [Button::Key(Key::Enter), Button::Key(Key::Space), Button::Pad(PadButton::South)]);
        }
        if !self.has_action(UI_BACK) {
            self.bind(UI_BACK, [Button::Key(Key::Escape), Button::Pad(PadButton::East)]);
        }
    }

    /// Captures the next physical key, mouse button, or gamepad button press once without
    /// triggering any gameplay actions or raw input queries.
    ///
    /// On the first call (while idle), arms capture for the next new button press and returns
    /// `None` so a button already pressed on the current tick (such as Confirm opening a rebind
    /// prompt) is never captured by mistake. Once a new button press is latched on `begin_tick`,
    /// that button is withheld from gameplay (`down`/`pressed`/`released` on actions, players,
    /// raw queries, and engine hotkeys) until released, and `capture()` returns `Some(button)`
    /// once and returns to idle.
    pub fn capture(&mut self) -> Option<Button> {
        match self.capture {
            CaptureState::Idle => {
                self.capture = CaptureState::Armed;
                None
            }
            CaptureState::Armed | CaptureState::Pending(_) => None,
            CaptureState::Ready(button) => {
                self.capture = CaptureState::Idle;
                Some(button)
            }
        }
    }

    /// Cancels any active or pending [`Input::capture`] session so subsequent presses go to
    /// gameplay as normal.
    pub fn cancel_capture(&mut self) {
        self.capture = CaptureState::Idle;
    }

    /// Returns `true` while [`Input::capture`] is waiting for or holding a captured button.
    pub fn is_capturing(&self) -> bool {
        self.capture != CaptureState::Idle
    }

    /// Checks whether assigning `button` to `(action, slot)` would conflict with any existing
    /// button binding slot on another action or another slot of `action`.
    pub fn conflict(&self, action: &str, slot: usize, button: impl Into<Button>) -> Option<RebindConflict> {
        let button = button.into();
        let id = button.id();
        for a in &self.actions {
            for (existing_slot, &existing_id) in a.buttons.iter().enumerate() {
                if existing_id == id && !(a.name == action && existing_slot == slot) {
                    return Some(RebindConflict { action: a.name.clone(), slot: existing_slot, button });
                }
            }
        }
        None
    }

    /// Replaces `action`'s button `slot` with `button` (or appends it when `slot >= len`).
    ///
    /// If another action or another slot already holds `button`, returns `Err(RebindConflict)`
    /// without modifying any binding so menus can prompt the player to swap or cancel cleanly.
    /// Rebinding `(action, slot)` to the button it already holds succeeds as a no-op.
    /// Updates [`Input::label`] and [`Input::hint`] immediately.
    pub fn rebind(&mut self, action: &str, slot: usize, button: impl Into<Button>) -> Result<(), RebindConflict> {
        let button = button.into();
        let id = button.id();
        if self.find(action).and_then(|a| a.buttons.get(slot)) == Some(&id) {
            return Ok(());
        }
        if let Some(conflict) = self.conflict(action, slot, button) {
            return Err(conflict);
        }
        let a = self.action_mut(action);
        if slot < a.buttons.len() {
            a.buttons[slot] = id;
        } else {
            a.buttons.push(id);
        }
        Ok(())
    }

    /// Rebinds `action`'s button `slot` to `button`, swapping slots cleanly if another action or
    /// slot already holds `button`.
    ///
    /// Returns `Some(conflict)` naming the action and slot that received `action`'s previous
    /// button (or had its conflicting slot removed when `action` had no previous button at
    /// `slot`), or `None` when no conflict existed. Updates [`Input::label`] and [`Input::hint`]
    /// immediately.
    pub fn swap_rebind(&mut self, action: &str, slot: usize, button: impl Into<Button>) -> Option<RebindConflict> {
        let button = button.into();
        let id = button.id();
        if self.find(action).and_then(|a| a.buttons.get(slot)) == Some(&id) {
            return None;
        }
        let conflict = self.conflict(action, slot, button);
        if let Some(ref c) = conflict {
            if c.action == action {
                let a = self.action_mut(action);
                if slot < a.buttons.len() {
                    a.buttons.swap(slot, c.slot);
                } else {
                    let moved = a.buttons.remove(c.slot);
                    a.buttons.push(moved);
                }
            } else {
                let previous = self.find(action).and_then(|a| a.buttons.get(slot).copied());
                if let Some(other) = self.actions.iter_mut().find(|a| a.name == c.action)
                    && c.slot < other.buttons.len()
                {
                    if let Some(prev_id) = previous {
                        if other.buttons.contains(&prev_id) {
                            other.buttons.remove(c.slot);
                        } else {
                            other.buttons[c.slot] = prev_id;
                        }
                    } else {
                        other.buttons.remove(c.slot);
                    }
                }
                let target = self.action_mut(action);
                if slot < target.buttons.len() {
                    target.buttons[slot] = id;
                } else {
                    target.buttons.push(id);
                }
            }
            return conflict;
        }
        let a = self.action_mut(action);
        if slot < a.buttons.len() {
            a.buttons[slot] = id;
        } else {
            a.buttons.push(id);
        }
        None
    }

    /// Returns the ordered button bindings currently active for `action` (empty if unbound).
    pub fn bindings(&self, action: &str) -> Vec<Button> {
        self.find(action)
            .map(|a| a.buttons.iter().filter_map(|&id| button_of(id)).collect())
            .unwrap_or_default()
    }

    /// Returns the physical button currently assigned to `action`'s zero-based `slot`, if any.
    pub fn binding_slot(&self, action: &str, slot: usize) -> Option<Button> {
        self.find(action).and_then(|a| a.buttons.get(slot)).and_then(|&id| button_of(id))
    }

    /// Overlays a single action's persisted button bindings when `action` is registered,
    /// preserving the default bindings registered via [`Input::bind`] for reset.
    pub fn apply_action_binding(&mut self, action: &str, buttons: &[Button]) {
        let Some(a) = self.actions.iter_mut().find(|a| a.name == action) else { return };
        a.buttons.clear();
        for &b in buttons {
            let id = b.id();
            if !a.buttons.contains(&id) {
                a.buttons.push(id);
            }
        }
    }

    /// Overlays persisted **Player Prefs** button bindings onto every matching registered
    /// action, preserving defaults registered via [`Input::bind`] for reset.
    pub fn apply_bindings(&mut self, bindings: &BTreeMap<String, Vec<Button>>) {
        for (action, buttons) in bindings {
            self.apply_action_binding(action, buttons);
        }
    }

    /// Restores `action`'s button bindings back to the defaults registered via [`Input::bind`].
    pub fn reset_binding(&mut self, action: &str) {
        if let Some(a) = self.actions.iter_mut().find(|a| a.name == action) {
            a.buttons.clone_from(&a.default_buttons);
        }
    }

    /// Restores every action's button bindings back to the defaults registered via [`Input::bind`].
    pub fn reset_bindings(&mut self) {
        for a in &mut self.actions {
            a.buttons.clone_from(&a.default_buttons);
        }
    }

    /// Binds a pair of keys to a named axis, in addition to the pairs it has:
    /// `input.bind_axis("move", Key::A, Key::D)`. `value` is -1 while the first is held,
    /// 1 while the second is, and 0 with both or neither.
    pub fn bind_axis(&mut self, action: &str, negative: impl Into<Button>, positive: impl Into<Button>) {
        let pair = (negative.into().id(), positive.into().id());
        let a = self.action_mut(action);
        if !a.axes.contains(&pair) {
            a.axes.push(pair);
        }
    }

    /// Adds a stick or trigger of the pad to a named axis: `input.bind_pad_axis("move",
    /// PadAxis::LeftX)`. Its amount is added to what the axis's key pairs give, and the sum
    /// is kept between -1 and 1.
    pub fn bind_pad_axis(&mut self, action: &str, axis: PadAxis) {
        let a = self.action_mut(action);
        if !a.pad_axes.contains(&axis) {
            a.pad_axes.push(axis);
        }
    }

    /// Removes an action and everything bound to it.
    pub fn unbind(&mut self, action: &str) {
        self.actions.retain(|a| a.name != action);
    }

    pub fn has_action(&self, action: &str) -> bool {
        self.find(action).is_some()
    }

    /// The name of every action, in the order each was first bound.
    pub fn actions(&self) -> impl Iterator<Item = &str> {
        self.actions.iter().map(|a| a.name.as_str())
    }

    /// Can the action be done on a gamepad: is it bound to a pad button, a pair of pad
    /// buttons or a stick? For checking that a game plays with a pad alone.
    pub fn bound_on_pad(&self, action: &str) -> bool {
        self.label_on(action, InputDevice::Gamepad).is_some()
    }

    /// The device the player used last: the keyboard and mouse, or a gamepad. A key or
    /// mouse button going down makes it the keyboard; a pad button going down, a stick or
    /// trigger pushed past half way, or a pad being connected makes it the gamepad.
    /// Unplugging the last pad makes it the keyboard again. Moving the mouse does not count,
    /// so that a nudged mouse does not take the prompts from a pad player.
    ///
    /// For what the game shows, not for what it does: the device is not in an `InputFrame`,
    /// so `update` must not act on it, or a replay would go another way.
    pub fn device(&self) -> InputDevice {
        self.device
    }

    /// Makes `device` the one in use, as when a settings screen fixes it. The next key,
    /// button or stick still changes it.
    pub fn set_device(&mut self, device: InputDevice) {
        self.device = device;
    }

    /// Physical button family of player `player`'s controller (`Xbox`, `PlayStation`,
    /// `Nintendo`, or `Generic`). Defaults to `PadFamily::Xbox` for valid slots until
    /// updated from hardware metadata or `set_pad_family`; returns `PadFamily::Generic`
    /// for out-of-range player indices. Live presentation metadata, never stored in
    /// `InputFrame`.
    pub fn pad_family(&self, player: usize) -> PadFamily {
        self.pad_families.get(player).copied().unwrap_or(PadFamily::Generic)
    }

    /// Sets player `player`'s controller button family (for gamepad connection detection,
    /// player overrides, and tests). Out-of-range player indices are ignored.
    pub fn set_pad_family(&mut self, player: usize, family: PadFamily) {
        if let Some(slot) = self.pad_families.get_mut(player) {
            *slot = family;
        }
    }

    /// Records which controls have registered inline **Rich Text** button icons so `hint`
    /// and `write_hint` emit `{icon:...}` tags for them and fall back to text for others.
    pub fn set_button_icons(&mut self, icons: ButtonIconSet) {
        self.button_icons = icons;
    }

    /// Clears registered inline button icons so `hint` and `write_hint` emit plain text labels.
    pub fn clear_button_icons(&mut self) {
        self.button_icons = ButtonIconSet::EMPTY;
    }

    /// Currently registered inline button-icon availability mask.
    pub fn button_icons(&self) -> ButtonIconSet {
        self.button_icons
    }

    fn active_pad_family(&self) -> PadFamily {
        self.pad_family(self.last_pad_player as usize)
    }

    /// What to show for an action on the device in use: `SPACE` for a jump bound to the
    /// space bar on the keyboard, `A` (Xbox) / `CROSS` (PlayStation) / `B` (Nintendo) for
    /// the same on a pad, `A/D` or `LS` for an axis. `None` if the action has nothing on
    /// that device, or was never bound.
    pub fn label(&self, action: &str) -> Option<Label> {
        self.label_for(action, self.device, self.active_pad_family())
    }

    /// What to show for an action on one device, whichever is in use, using the active
    /// pad's family when `device` is `InputDevice::Gamepad`. The first thing bound on that
    /// device is shown: a button, else (on a pad) a stick or trigger, else a pair. A pair
    /// on the d-pad is shown as `DPAD`. Mouse buttons count as the keyboard's.
    pub fn label_on(&self, action: &str, device: InputDevice) -> Option<Label> {
        self.label_for(action, device, self.active_pad_family())
    }

    /// What to show for an action on `device` with explicit controller `family`.
    pub fn label_for(&self, action: &str, device: InputDevice, family: PadFamily) -> Option<Label> {
        let a = self.find(action)?;
        let pad = device == InputDevice::Gamepad;
        if let Some(&b) = a.buttons.iter().find(|&&b| is_pad(b) == pad) {
            return Some(Label::One(label_of_for(b, family)));
        }
        if pad && let Some(axis) = a.pad_axes.first() {
            return Some(Label::One(axis.label_for(family)));
        }
        let &(n, p) = a.axes.iter().find(|&&(n, p)| is_pad(n) == pad && is_pad(p) == pad)?;
        Some(if is_dpad(n) && is_dpad(p) { Label::One("DPAD") } else { Label::Pair(label_of_for(n, family), label_of_for(p, family)) })
    }

    /// A line of text that names controls, for the device in use: each `{action}` becomes
    /// the action's label (or `{icon:...}` tag when button icons are registered), so
    /// `"{jump} JUMP  {dig} DIG"` reads `"SPACE JUMP  J DIG"` on the keyboard and
    /// `"A JUMP  X DIG"` on an Xbox pad (`"CROSS JUMP  SQUARE DIG"` on PlayStation). An
    /// action with nothing on that device is named by what it has on the other. A name
    /// that was never bound is left as written, braces and all, so that the mistake shows.
    /// Allocates the line; use `write_hint` for zero-allocation steady-state formatting.
    pub fn hint(&self, template: &str) -> String {
        self.hint_for(template, self.device, self.active_pad_family())
    }

    /// `hint` for one device, whichever is in use: for sizing a sign that must fit the line
    /// as either device shows it.
    pub fn hint_on(&self, template: &str, device: InputDevice) -> String {
        self.hint_for(template, device, self.active_pad_family())
    }

    /// `hint` for an explicit device and controller `family`. Allocates the line; use
    /// `write_hint_for` or `hint_into` for zero-allocation steady-state formatting.
    pub fn hint_for(&self, template: &str, device: InputDevice, family: PadFamily) -> String {
        let mut out = String::with_capacity(template.len());
        self.write_hint_for(template, device, family, &mut out);
        out
    }

    /// Formats `template` into `out` for the device and pad family in use with zero heap
    /// allocations. Controls with a registered button icon (`set_button_icons`) emit
    /// `{icon:...}` **Rich Text** tags; controls without one emit their family-accurate text
    /// label; unknown `{...}` tags (including **Rich Text** markup like `{color:#ff0000}` and
    /// `{/}`) and escaped `{{` pairs are preserved verbatim.
    pub fn write_hint(&self, template: &str, out: &mut impl std::fmt::Write) {
        self.write_hint_for(template, self.device, self.active_pad_family(), out);
    }

    /// Zero-allocation equivalent of `hint_on`.
    pub fn write_hint_on(&self, template: &str, device: InputDevice, out: &mut impl std::fmt::Write) {
        self.write_hint_for(template, device, self.active_pad_family(), out);
    }

    /// Zero-allocation equivalent of `hint_for`.
    pub fn write_hint_for(&self, template: &str, device: InputDevice, family: PadFamily, out: &mut impl std::fmt::Write) {
        let other = match device {
            InputDevice::Keyboard => InputDevice::Gamepad,
            InputDevice::Gamepad => InputDevice::Keyboard,
        };
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            let _ = out.write_str(&rest[..open]);
            if rest[open..].starts_with("{{") {
                let _ = out.write_str("{{");
                rest = &rest[open + 2..];
                continue;
            }
            let Some(close) = rest[open + 1..].find('}').map(|c| open + 1 + c) else {
                let _ = out.write_str(&rest[open..]);
                return;
            };
            let name = &rest[open + 1..close];
            if !self.write_action_prompt(name, device, family, out) && !self.write_action_prompt(name, other, family, out) {
                let _ = out.write_str(&rest[open..=close]);
            }
            rest = &rest[close + 1..];
        }
        let _ = out.write_str(rest);
    }

    /// Clears `buf`, formats `template` into it without allocating, and returns the slice.
    pub fn hint_into<'b, const N: usize>(&self, template: &str, buf: &'b mut StackStr<N>) -> &'b str {
        buf.clear();
        self.write_hint(template, buf);
        buf.as_str()
    }

    /// Formats a single physical [`Button`] into `out` using the active pad family, emitting
    /// `{icon:...}` **Rich Text** markup when a button icon is registered and its family-accurate
    /// textual label otherwise. Zero heap allocations.
    pub fn write_button_hint(&self, button: Button, out: &mut impl std::fmt::Write) {
        self.write_button_prompt(button.id(), self.active_pad_family(), out);
    }

    fn write_button_prompt(&self, id: u8, family: PadFamily, out: &mut impl std::fmt::Write) {
        let slot = ButtonIconSlot::from_id(id, family);
        if self.button_icons.contains(slot) {
            slot.write_icon_tag(out);
        } else {
            let _ = out.write_str(label_of_for(id, family));
        }
    }

    fn write_action_prompt(&self, action: &str, device: InputDevice, family: PadFamily, out: &mut impl std::fmt::Write) -> bool {
        let Some(a) = self.find(action) else { return false };
        let pad = device == InputDevice::Gamepad;
        if let Some(&b) = a.buttons.iter().find(|&&b| is_pad(b) == pad) {
            self.write_button_prompt(b, family, out);
            return true;
        }
        if pad && let Some(&axis) = a.pad_axes.first() {
            let slot = ButtonIconSlot::Pad(family, PadIcon::from_axis(axis));
            if self.button_icons.contains(slot) {
                slot.write_icon_tag(out);
            } else {
                let _ = out.write_str(axis.label_for(family));
            }
            return true;
        }
        let Some(&(n, p)) = a.axes.iter().find(|&&(n, p)| is_pad(n) == pad && is_pad(p) == pad) else {
            return false;
        };
        if is_dpad(n) && is_dpad(p) {
            let slot = ButtonIconSlot::Pad(family, PadIcon::DPad);
            if self.button_icons.contains(slot) {
                slot.write_icon_tag(out);
            } else {
                let _ = out.write_str("DPAD");
            }
        } else {
            self.write_button_prompt(n, family, out);
            let _ = out.write_str("/");
            self.write_button_prompt(p, family, out);
        }
        true
    }

    /// Like `Input::hint`, resolving a localization key (or inline `{tr:key}` references) through
    /// `locale` before expanding `{action}` control labels for the active device.
    pub fn hint_localized(&self, locale: &crate::locale::Localization, template_or_key: &str) -> String {
        locale.hint(self, template_or_key)
    }

    /// Like `Input::hint_on`, resolving a localization key (or inline `{tr:key}` references) through
    /// `locale` before expanding `{action}` control labels for `device`.
    pub fn hint_localized_on(&self, locale: &crate::locale::Localization, template_or_key: &str, device: InputDevice) -> String {
        locale.hint_on(self, template_or_key, device)
    }

    fn action_mut(&mut self, name: &str) -> &mut Action {
        let i = self.actions.iter().position(|a| a.name == name).unwrap_or_else(|| {
            self.actions.push(Action { name: name.to_string(), buttons: Vec::new(), default_buttons: Vec::new(), axes: Vec::new(), pad_axes: Vec::new() });
            self.actions.len() - 1
        });
        &mut self.actions[i]
    }

    fn find(&self, name: &str) -> Option<&Action> {
        self.actions.iter().find(|a| a.name == name)
    }

    /// Is the action held? For an axis: is it away from the middle? An action that was
    /// never bound is never held.
    pub fn down(&self, action: &str) -> bool {
        self.find(action).is_some_and(|a| self.merged.down(a))
    }

    /// Did a key or button bound to the action go down this tick? True for exactly one
    /// tick. A stick moving does not count: sticks have amounts, not presses.
    pub fn pressed(&self, action: &str) -> bool {
        self.find(action).is_some_and(|a| self.merged.pressed(a))
    }

    /// Did a key or button bound to the action go up this tick? True for exactly one tick.
    pub fn released(&self, action: &str) -> bool {
        self.find(action).is_some_and(|a| self.merged.released(a))
    }

    /// The action as a number: an axis from -1 to 1, a button action 0 or 1. An action
    /// that was never bound is 0.
    pub fn value(&self, action: &str) -> f32 {
        self.find(action).map_or(0.0, |a| self.merged.value(a))
    }

    /// One player's input in this tick, read through the same actions. Player 0 reads the
    /// keyboard, the mouse and its own pad. Players 1 to `MAX_PLAYERS - 1` read their own
    /// pad alone. Any other player reads nothing, as an action that was never bound does.
    pub fn player(&self, n: usize) -> Player<'_> {
        Player { input: self, view: self.view(n), seats: self.seats, n }
    }

    fn view(&self, player: usize) -> View {
        match self.pads.get(player) {
            Some(pad) if player == 0 => self.merged.with_pad(pad),
            Some(pad) => View::NONE.with_pad(pad),
            None => View::NONE,
        }
    }

    pub fn pad_down(&self, b: PadButton) -> bool {
        self.merged.down.get(b as u8)
    }
    pub fn pad_pressed(&self, b: PadButton) -> bool {
        self.merged.pressed.get(b as u8)
    }
    pub fn pad_released(&self, b: PadButton) -> bool {
        self.merged.released.get(b as u8)
    }

    /// How far a stick or trigger is pushed: a stick axis from -1 to 1 with right and down
    /// positive, a trigger from 0 to 1. Small amounts near the middle are already removed.
    pub fn pad_axis(&self, a: PadAxis) -> f32 {
        self.merged.axes[a as usize]
    }

    /// The cursor in virtual screen pixels, as it was when this tick began (`set_mouse_screen`).
    pub fn mouse_screen(&self) -> Vec2 {
        self.mouse_screen
    }

    /// What the game can read this tick, as one value.
    pub fn frame(&self) -> InputFrame {
        InputFrame {
            down: self.merged.down.0,
            pressed: self.merged.pressed.0,
            released: self.merged.released.0,
            mouse_window: self.mouse_window.into(),
            mouse_world: self.mouse_world.into(),
            pad_axes: self.merged.axes,
            mouse_screen: self.mouse_screen.into(),
            seats: self.seats,
            _spare: 0,
            players: self.pads,
        }
    }

    /// Runs `f` with the input reading `frame` in place of this tick's: the same actions,
    /// read from a recorded frame. This is how Rust code drives an echo (`Actors::set_input`):
    /// `ctx.input.with_frame(&ctx.actors.input(echo).unwrap_or_default(), |input| ...)`.
    /// The live input is back when `f` returns; latched presses are not touched.
    pub fn with_frame<R>(&mut self, frame: &InputFrame, f: impl FnOnce(&Input) -> R) -> R {
        let live = self.frame();
        let live_text = std::mem::take(&mut self.tick_text);
        self.load(frame);
        let result = f(self);
        self.load(&live);
        self.tick_text = live_text;
        result
    }

    /// Reads `frame` in place of the live input until `read_live`: what an echo's Lua
    /// behaviour sees while it runs. The live input is put aside once, however many calls.
    #[doc(hidden)]
    pub fn read_as(&mut self, frame: &InputFrame) {
        if self.aside.is_none() {
            self.aside = Some(self.frame());
            self.aside_text = std::mem::take(&mut self.tick_text);
        } else {
            self.tick_text.clear();
        }
        self.load(frame);
    }

    /// Puts the live input back after `read_as`. Does nothing if it was not put aside.
    #[doc(hidden)]
    pub fn read_live(&mut self) {
        if let Some(live) = self.aside.take() {
            self.load(&live);
            self.tick_text = std::mem::take(&mut self.aside_text);
        }
    }

    fn load(&mut self, frame: &InputFrame) {
        self.merged = View { down: Bits(frame.down), pressed: Bits(frame.pressed), released: Bits(frame.released), axes: frame.pad_axes };
        (self.mouse_window, self.mouse_world, self.mouse_screen) = (frame.mouse_window.into(), frame.mouse_world.into(), frame.mouse_screen.into());
        (self.seats, self.pads) = (frame.seats.known(), frame.players.map(|pad| PadState { _spare: 0, ..pad }));
    }

    /// Keeps the input of the last `ticks` ticks played, so that `track` can copy a stretch
    /// of it for an echo; 0 stops keeping it. Call it at start-up: the memory, 232 bytes a
    /// tick, is taken at once and never grows. Calling it again forgets what was kept.
    /// Off, which is the default, nothing is kept and a tick pays one `Option` check.
    pub fn keep_history(&mut self, ticks: usize) {
        self.history = (ticks > 0).then(|| Box::new(FrameRing { frames: vec![InputFrame::default(); ticks], oldest: 0, next: 0 }));
    }

    /// The ticks played whose input is kept for `track`: empty unless `keep_history` was called.
    pub fn history_range(&self) -> std::ops::Range<u64> {
        self.history.as_ref().map_or(0..0, |h| h.oldest..h.next)
    }

    /// The input of the ticks played from `from` up to, not including, `to`, as a track an
    /// actor can be driven by (`Actors::set_input`). Only the ticks still kept are in it
    /// (`history_range`), so it is shorter than asked when `from` is older than what is
    /// kept, and empty without `keep_history`. The ticks are ticks played (`Time::played`),
    /// which a rewind the game asks for does not turn back. Allocates the track once.
    pub fn track(&self, from: u64, to: u64) -> InputTrack {
        let Some(h) = &self.history else { return InputTrack::default() };
        let (from, to) = (from.max(h.oldest), to.min(h.next));
        let n = h.frames.len() as u64;
        InputTrack { frames: (from..to).map(|t| h.frames[(t % n) as usize]).collect(), looped: false }
    }

    /// Adds this tick's input to the history, under the tick played. The engine calls it
    /// once per tick, after the input was taken.
    #[doc(hidden)]
    pub fn remember(&mut self, played: u64) {
        let frame = self.frame();
        if let Some(h) = &mut self.history {
            h.record(played, frame);
        }
    }

    /// Captures the echo input history ring (`Input::keep_history`) for a World Save.
    /// Returns `None` when echo history is disabled.
    #[cfg(feature = "save")]
    pub fn to_save_history(&self) -> Option<InputHistorySave> {
        let h = self.history.as_ref()?;
        let cap = h.frames.len();
        let n = cap as u64;
        let frames = (h.oldest..h.next).map(|t| h.frames[(t % n) as usize].to_save()).collect();
        Some(InputHistorySave { capacity: cap, oldest: h.oldest, next: h.next, frames })
    }

    /// Validates a saved echo input history ring without mutating live state (rule R10).
    #[cfg(feature = "save")]
    pub fn check_save_history(save: &InputHistorySave) -> Result<(), String> {
        const MAX_INPUT_HISTORY_CAPACITY: usize = 65_536;
        if save.capacity == 0 || save.capacity > MAX_INPUT_HISTORY_CAPACITY {
            return Err(format!(
                "world save input history capacity {} is out of range (1..={MAX_INPUT_HISTORY_CAPACITY})",
                save.capacity
            ));
        }
        if save.oldest > save.next {
            return Err(format!(
                "world save input history oldest tick {} exceeds next tick {}",
                save.oldest, save.next
            ));
        }
        if save.frames.len() > save.capacity {
            return Err(format!(
                "world save input history has {} frames, exceeding capacity {}",
                save.frames.len(),
                save.capacity
            ));
        }
        let span = save.next - save.oldest;
        if span != save.frames.len() as u64 {
            return Err(format!(
                "world save input history frame count {} does not match tick range {}..{}",
                save.frames.len(),
                save.oldest,
                save.next
            ));
        }
        Ok(())
    }

    /// Atomically restores a validated echo input history ring (`None` clears an existing ring).
    #[cfg(feature = "save")]
    pub fn load_save_history(&mut self, save: Option<&InputHistorySave>) {
        let Some(h) = save else {
            if let Some(ring) = &mut self.history {
                ring.oldest = 0;
                ring.next = 0;
            }
            return;
        };
        let ring_cap = self.history.as_ref().map_or(h.capacity, |r| r.frames.len()).max(h.frames.len()).max(1);
        let mut ring = FrameRing { frames: vec![InputFrame::default(); ring_cap], oldest: h.oldest, next: h.next };
        let n = ring_cap as u64;
        for (i, frame) in h.frames.iter().enumerate() {
            let tick = h.oldest + i as u64;
            ring.frames[(tick % n) as usize] = InputFrame::from_save(frame);
        }
        ring.oldest = ring.oldest.max(ring.next.saturating_sub(ring_cap as u64));
        self.history = Some(Box::new(ring));
    }

    /// Makes this tick's input what a recorded frame says, whatever the keyboard, the mouse
    /// and the pads are doing. What happened on them meanwhile is dropped, with who joined
    /// and who left and any typed text; keys and buttons still held stay known, and so does
    /// who is seated.
    #[doc(hidden)]
    pub fn set_frame(&mut self, frame: &InputFrame) {
        self.load(frame);
        self.replaying = true;
        self.rumble.clear();
        self.press_latch = Bits::default();
        self.release_latch = Bits::default();
        for p in &mut self.players {
            (p.press_latch, p.release_latch) = (0, 0);
        }
        self.seat_latch.latch();
        self.text_latch.clear();
        self.tick_text.clear();
        if matches!(self.capture, CaptureState::Pending(_) | CaptureState::Ready(_)) {
            self.capture = CaptureState::Idle;
        }
    }

    /// Like `set_frame`, also setting this tick's committed typed text from an `InputLog`.
    #[doc(hidden)]
    pub fn set_frame_with_text(&mut self, frame: &InputFrame, text: &str) {
        self.set_frame(frame);
        if !text.is_empty() {
            let kept = &text[..text.floor_char_boundary(MAX_TICK_TEXT)];
            self.tick_text.push_str(kept);
        }
    }

    /// The committed UTF-8 text typed in this tick (keyboard characters and committed IME
    /// text), latched once per tick like `key_pressed` and replayed identically from
    /// `InputLog`. Empty when nothing was typed this tick.
    pub fn text(&self) -> &str {
        &self.tick_text
    }

    /// Feeds committed UTF-8 text typed by the player (keyboard layout text, committed IME
    /// text, or headless test injection). Control characters are ignored; what exceeds a
    /// tick's 1,024-byte limit is cut cleanly at a UTF-8 character boundary.
    pub fn type_text(&mut self, text: &str) {
        let mut accepted = false;
        for c in text.chars().filter(|c| !c.is_control()) {
            #[cfg(feature = "debug-overlay")]
            let _ = self.typed.push(c);
            let n = c.len_utf8();
            if self.text_latch.len() + n <= MAX_TICK_TEXT {
                self.text_latch.push(c);
                accepted = true;
            } else {
                break;
            }
        }
        if accepted {
            self.device = InputDevice::Keyboard;
        }
    }

    /// The live IME pre-edit composition text and optional selected byte-offset range
    /// `(start, end)` within it, or `None` when no IME composition is active.
    ///
    /// Live display state (like `Input::device()`): not latched per tick and not recorded in
    /// `InputFrame` or `InputLog`. Game logic in `update` must not branch on it.
    pub fn composing(&self) -> Option<(&str, Option<(usize, usize)>)> {
        (!self.composing.is_empty()).then_some((&self.composing, self.composing_cursor))
    }

    /// Updates the live IME pre-edit composition text and optional cursor byte range.
    /// An empty `text` clears the composing state. Out-of-bounds or mid-character byte
    /// offsets are clamped to valid UTF-8 character boundaries with `start <= end`.
    pub fn set_composing(&mut self, text: &str, cursor: Option<(usize, usize)>) {
        self.composing.clear();
        if text.is_empty() {
            self.composing_cursor = None;
            return;
        }
        let kept = &text[..text.floor_char_boundary(MAX_TICK_TEXT)];
        if kept.is_empty() {
            self.composing_cursor = None;
            return;
        }
        self.composing.push_str(kept);
        self.composing_cursor = cursor.map(|(a, b)| {
            let a = self.composing.floor_char_boundary(a.min(self.composing.len()));
            let b = self.composing.floor_char_boundary(b.min(self.composing.len()));
            if a <= b { (a, b) } else { (b, a) }
        });
    }

    /// Clears any active live IME pre-edit composition text.
    pub fn clear_composing(&mut self) {
        self.composing.clear();
        self.composing_cursor = None;
    }

    pub fn key_down(&self, k: Key) -> bool {
        self.merged.down.get(k as u8)
    }
    pub fn key_pressed(&self, k: Key) -> bool {
        self.merged.pressed.get(k as u8)
    }
    pub fn key_released(&self, k: Key) -> bool {
        self.merged.released.get(k as u8)
    }
    pub fn mouse_down(&self, b: MouseButton) -> bool {
        self.merged.down.get(b as u8)
    }
    pub fn mouse_pressed(&self, b: MouseButton) -> bool {
        self.merged.pressed.get(b as u8)
    }
    pub fn mouse_released(&self, b: MouseButton) -> bool {
        self.merged.released.get(b as u8)
    }

    /// -1, 0 or 1 from a pair of keys.
    pub fn axis(&self, negative: Key, positive: Key) -> f32 {
        (self.key_down(positive) as i32 - self.key_down(negative) as i32) as f32
    }

    fn set_raw(&mut self, id: u8, down: bool) {
        if down && !self.raw.get(id) {
            if matches!(self.capture, CaptureState::Armed)
                && let Some(btn) = button_of(id)
            {
                self.capture = CaptureState::Pending(btn);
                self.raw.set(id, true);
                self.withheld.set(id, true);
                self.press_latch.set(id, false);
                self.release_latch.set(id, false);
                self.frame_press.set(id, false);
                if is_pad(id) {
                    let mask = !pad_bit(id);
                    for p in &mut self.players {
                        p.press_latch &= mask;
                        p.release_latch &= mask;
                    }
                }
                return;
            }
            let before = if self.frame_press.get(id) { self.held_at_presses[id as usize] } else { Bits::default() };
            self.held_at_presses[id as usize] = before.or(self.raw);
            self.press_latch.set(id, true);
            self.frame_press.set(id, true);
        }
        if !down && self.raw.get(id) {
            if self.withheld.get(id) {
                self.withheld.set(id, false);
                if is_pad(id) {
                    let mask = !pad_bit(id);
                    for p in &mut self.players {
                        p.press_latch &= mask;
                        p.release_latch &= mask;
                    }
                }
            } else {
                self.release_latch.set(id, true);
            }
        }
        self.raw.set(id, down);
    }

    fn merge_pad_button(&mut self, id: u8) {
        let bit = pad_bit(id);
        self.set_raw(id, self.players.iter().any(|p| p.raw & bit != 0));
    }

    /// Did the key or button go down since the last displayed frame, even if it is up again?
    /// For the engine's own hotkeys, which act once per press and must work while the game
    /// is paused and no tick takes input.
    #[doc(hidden)]
    pub fn frame_pressed(&self, b: impl Into<Button>) -> bool {
        self.frame_press.get(b.into().id())
    }

    /// Is the key or button down now, or was it at some moment since the last displayed frame?
    /// For the hotkeys that act for as long as they are held.
    #[doc(hidden)]
    pub fn frame_down(&self, b: impl Into<Button>) -> bool {
        let id = b.into().id();
        self.raw.get(id) || self.frame_press.get(id)
    }

    #[doc(hidden)]
    pub fn frame_pressed_while(&self, b: impl Into<Button>, with: impl Into<Button>) -> bool {
        let id = b.into().id();
        self.frame_press.get(id) && self.held_at_presses[id as usize].get(with.into().id())
    }

    /// Forgets the presses the hotkeys have read. Once per displayed frame.
    #[doc(hidden)]
    pub fn end_frame(&mut self) {
        self.frame_press = Bits::default();
    }

    /// Feeds a key change at the start of the next displayed frame, where the window's own key
    /// events land: the engine's keys (Alt+Enter, the debug keys) read it before any tick does.
    /// For a game that scripts its own keys from `update`, where `set_key` reaches the next
    /// tick at once, and that tick can run in the same frame before the engine's keys look.
    /// Changes arrive in the order queued, so Alt queued before Enter holds Alt at Enter's press.
    pub fn queue_key(&mut self, k: Key, down: bool) {
        self.queued.push((k, down));
    }

    #[doc(hidden)]
    pub fn feed_queued_keys(&mut self) {
        for (k, down) in std::mem::take(&mut self.queued) {
            self.set_key(k, down);
        }
    }

    /// Feeds a key change. The window loop calls this; tests and replays can too.
    pub fn set_key(&mut self, k: Key, down: bool) {
        if down {
            self.device = InputDevice::Keyboard;
        }
        self.set_raw(k as u8, down);
    }

    /// Moves the mouse to `at` in window pixels, or says it left the window with `None`. The
    /// game keeps the last position; the debug panel stops showing what is under it.
    pub fn set_cursor(&mut self, at: Option<Vec2>) {
        if let Some(at) = at {
            self.mouse_window = at;
            self.mouse_screen_source = MouseScreenSource::Window;
        }
        #[cfg(feature = "debug-overlay")]
        {
            self.cursor_inside = at.is_some();
        }
    }

    pub fn set_mouse_button(&mut self, b: MouseButton, down: bool) {
        if down {
            self.device = InputDevice::Keyboard;
        }
        self.set_raw(b as u8, down);
    }

    /// Feeds a pad button change for player 0 (`set_player_pad_button`). The gamepad reader
    /// calls this; tests and tools can too, with no pad connected.
    pub fn set_pad_button(&mut self, b: PadButton, down: bool) {
        self.set_player_pad_button(0, b, down);
    }

    /// Feeds how far a stick or trigger of player 0 is pushed (`set_player_pad_axis`).
    pub fn set_pad_axis(&mut self, a: PadAxis, value: f32) {
        self.set_player_pad_axis(0, a, value);
    }

    /// Lets go of every player's pad buttons and centres every stick, as when a pad is
    /// unplugged. Every player loses its seat (`release_player`).
    pub fn release_pad(&mut self) {
        for player in 0..MAX_PLAYERS {
            self.release_player(player);
        }
        self.raw_axes = [0.0; PAD_AXES];
    }

    /// Feeds a button change on one player's pad. A press seats the player, who reads as
    /// joined in the next tick if it had no seat. The merged view holds the button while any
    /// player does. A player of `MAX_PLAYERS` or more is ignored.
    pub fn set_player_pad_button(&mut self, player: usize, b: PadButton, down: bool) {
        let Some(live) = self.players.get_mut(player) else { return };
        if down {
            self.device = InputDevice::Gamepad;
            self.last_pad_player = player as u8;
        }
        if live.set(pad_bit(b as u8), down) {
            self.seat_latch.seat(player);
        }
        self.merge_pad_button(b as u8);
    }

    /// Feeds how far a stick or trigger of one player's pad is pushed, from -1 to 1. Anything
    /// else is brought into that range, and a value that is not a number counts as 0. The
    /// merged view's stick is where the player who moved it last has it. A stick seats no
    /// one. A player of `MAX_PLAYERS` or more is ignored.
    pub fn set_player_pad_axis(&mut self, player: usize, a: PadAxis, value: f32) {
        let Some(live) = self.players.get_mut(player) else { return };
        let value = if value.is_nan() { 0.0 } else { value.clamp(-1.0, 1.0) };
        // Pushed past half way just now, not held there: a trigger that rests at one end
        // does not keep taking the prompts back from the keyboard.
        if value.abs() >= PAD_IN_USE && live.raw_axes[a as usize].abs() < PAD_IN_USE {
            self.device = InputDevice::Gamepad;
            self.last_pad_player = player as u8;
        }
        live.raw_axes[a as usize] = value;
        self.raw_axes[a as usize] = value;
    }

    /// Lets go of one player's pad buttons, centres its sticks and takes its seat, as when
    /// its pad is unplugged. A player who had a seat reads as left in the next tick. The
    /// merged view's stick goes to the centre where this player's was away from it.
    pub fn release_player(&mut self, player: usize) {
        let Some(live) = self.players.get_mut(player) else { return };
        let (held, axes) = (live.raw, std::mem::take(&mut live.raw_axes));
        for id in (PadButton::South as u8..=PadButton::DPadRight as u8).filter(|&id| held & pad_bit(id) != 0) {
            self.players[player].set(pad_bit(id), false);
            self.merge_pad_button(id);
        }
        for (merged, own) in self.raw_axes.iter_mut().zip(axes) {
            if own != 0.0 {
                *merged = 0.0;
            }
        }
        self.seat_latch.unseat(player);
        self.rumble.clear_player(player);
    }

    /// Requests gamepad force-feedback rumble for `player` (`0..MAX_PLAYERS`) with low-frequency
    /// (`strong`) and high-frequency (`weak`) motor intensities clamped to `0.0..=1.0`, lasting
    /// `ticks` ticks. Overlapping requests keep the stronger intensity per motor and count down
    /// each tick. Not game state: ignored during replay and focus loss, stopped immediately on
    /// pause, rewind, and focus loss, never recorded in `InputFrame` or `InputLog`, and a silent
    /// no-op without the `gamepad` feature or a rumble-capable pad.
    pub fn rumble(&mut self, player: usize, strong: f32, weak: f32, ticks: u32) {
        if self.replaying || self.focus_lost() || self.release_latch.get(FOCUS_LOST) {
            return;
        }
        self.rumble.push(player, strong, weak, ticks);
    }

    /// Stops all active rumble for every player immediately.
    pub fn stop_rumble(&mut self) {
        self.rumble.clear();
    }

    /// Stops all active rumble for one player immediately.
    pub fn stop_player_rumble(&mut self, player: usize) {
        self.rumble.clear_player(player);
    }

    /// Active force-feedback motor intensities for `player` (`0..MAX_PLAYERS`).
    /// Used by the `gamepad` hardware adapter and pure-CPU tests; never game state.
    pub fn rumble_state(&self, player: usize) -> Rumble {
        self.rumble.levels(player)
    }

    /// Advances the rumble queue by one tick when a tick did not run `begin_tick` (for example
    /// during hit-stop).
    #[doc(hidden)]
    pub fn tick_rumble(&mut self) {
        self.rumble.tick();
    }

    /// Puts the cursor at `p`, in virtual screen pixels, for the next tick. A point that is
    /// not finite is ignored.
    pub fn set_mouse_screen(&mut self, p: Vec2) {
        if p.is_finite() {
            self.raw_mouse_screen = p;
            self.mouse_screen_source = MouseScreenSource::Explicit;
        }
    }

    /// Syncs the virtual-screen cursor from the window cursor when the cursor came from
    /// `set_cursor` (preserving explicit `set_mouse_screen` overrides and keeping `Vec2::ZERO`
    /// when no cursor event has arrived).
    #[doc(hidden)]
    pub fn sync_mouse_screen(&mut self, p: Vec2) {
        if self.mouse_screen_source == MouseScreenSource::Window && p.is_finite() {
            self.raw_mouse_screen = p;
        }
    }

    /// Lets go of every key and mouse button, as when the window loses focus: the window
    /// stops hearing about them then, and not every platform reports the releases.
    pub fn release_keyboard_and_mouse(&mut self) {
        for id in (0..128).filter(|&id| !is_pad(id)) {
            self.set_raw(id, false);
        }
    }

    /// Feeds the window losing focus. The window loop calls this; tests and tools can too.
    /// It lets go of every key and mouse button (`release_keyboard_and_mouse`), clears any
    /// active IME pre-edit composition, and makes `focus_lost` true in the next tick.
    pub fn lose_focus(&mut self) {
        self.release_keyboard_and_mouse();
        self.clear_composing();
        self.release_latch.set(FOCUS_LOST, true);
        self.rumble.clear();
    }

    /// Did the window lose focus since the last tick? True for one tick, the tick that
    /// reports as released the keys and mouse buttons the engine let go of then. The player
    /// did not let go of them: a game that acts when a held button is let go, such as one
    /// that fires where the player aimed, backs out in this tick instead. It is part of the
    /// tick's `InputFrame`, so a replay sees it where the game did.
    pub fn focus_lost(&self) -> bool {
        self.merged.released.get(FOCUS_LOST)
    }

    /// Withholds `b` from the game, as a press the panel claims is: the next tick does not see
    /// it pressed, held or let go, nor any tick after while it stays down, and no later hotkey
    /// or the panel sees it pressed this frame. For the engine's own keys, once they acted.
    #[doc(hidden)]
    pub fn withhold(&mut self, b: impl Into<Button>) {
        let id = b.into().id();
        self.withheld.set(id, true);
        self.frame_press.set(id, false);
        self.drop_withheld();
    }

    fn drop_withheld(&mut self) {
        self.press_latch = self.press_latch.minus(self.withheld);
        self.release_latch = self.release_latch.minus(self.withheld);
        let pad = self.withheld.pad();
        for p in &mut self.players {
            (p.press_latch, p.release_latch) = (p.press_latch & !pad, p.release_latch & !pad);
        }
        self.withheld = self.withheld.and(self.raw);
    }

    /// Latches everything that happened since the last tick. A press and release
    /// between two ticks still shows up as one tick of `pressed`.
    #[doc(hidden)]
    pub fn begin_tick(&mut self) {
        self.replaying = false;
        self.rumble.tick();
        self.merged.pressed = self.press_latch.minus(self.withheld);
        self.merged.released = self.release_latch.minus(self.withheld);
        self.merged.down = self.raw.minus(self.withheld).or(self.merged.pressed);
        self.merged.axes = self.raw_axes;
        self.press_latch = Bits::default();
        self.release_latch = Bits::default();
        let withheld = self.withheld.pad();
        for (pad, live) in self.pads.iter_mut().zip(&mut self.players) {
            *pad = live.latch(withheld);
        }
        self.seats = self.seat_latch.latch();
        self.mouse_screen = self.raw_mouse_screen;
        self.tick_text.clear();
        if !self.text_latch.is_empty() {
            std::mem::swap(&mut self.tick_text, &mut self.text_latch);
        }
        self.capture = match self.capture {
            CaptureState::Pending(btn) => CaptureState::Ready(btn),
            CaptureState::Ready(_) => CaptureState::Idle,
            other => other,
        };
    }
}

/// One player's input in one tick (`Input::player`): the same actions as `Input`, read from
/// that player's controls alone.
#[derive(Copy, Clone)]
pub struct Player<'a> {
    input: &'a Input,
    view: View,
    seats: Seats,
    n: usize,
}

impl Player<'_> {
    /// Is the action held by this player? See `Input::down`.
    pub fn down(&self, action: &str) -> bool {
        self.input.find(action).is_some_and(|a| self.view.down(a))
    }

    /// Did this player press the action this tick? See `Input::pressed`.
    pub fn pressed(&self, action: &str) -> bool {
        self.input.find(action).is_some_and(|a| self.view.pressed(a))
    }

    /// Did this player let go of the action this tick? See `Input::released`.
    pub fn released(&self, action: &str) -> bool {
        self.input.find(action).is_some_and(|a| self.view.released(a))
    }

    /// The action as a number, for this player. See `Input::value`.
    pub fn value(&self, action: &str) -> f32 {
        self.input.find(action).map_or(0.0, |a| self.view.value(a))
    }

    pub fn pad_down(&self, b: PadButton) -> bool {
        self.view.down.get(b as u8)
    }
    pub fn pad_pressed(&self, b: PadButton) -> bool {
        self.view.pressed.get(b as u8)
    }
    pub fn pad_released(&self, b: PadButton) -> bool {
        self.view.released.get(b as u8)
    }

    /// How far this player's own stick or trigger is pushed. See `Input::pad_axis`.
    pub fn pad_axis(&self, a: PadAxis) -> f32 {
        self.view.axes[a as usize]
    }

    /// Does this player have a seat? A press on its pad gives it one, and
    /// `Input::release_player` takes it.
    pub fn seated(&self) -> bool {
        self.seats.seated(self.n)
    }

    /// Did this player take a seat in this tick? True for one tick.
    pub fn joined(&self) -> bool {
        self.seats.joined(self.n)
    }

    /// Did this player lose its seat in this tick? True for one tick.
    pub fn left(&self) -> bool {
        self.seats.left(self.n)
    }

    /// Physical button family of this player's controller. See `Input::pad_family`.
    pub fn pad_family(&self) -> PadFamily {
        self.input.pad_family(self.n)
    }

    fn device(&self) -> InputDevice {
        if self.n == 0 { self.input.device() } else { InputDevice::Gamepad }
    }

    /// What to show for an action for this player (using player 0's active device, or
    /// `InputDevice::Gamepad` for players 1..`MAX_PLAYERS`, tailored to this player's pad family).
    pub fn label(&self, action: &str) -> Option<Label> {
        self.input.label_for(action, self.device(), self.pad_family())
    }

    /// Formats a hint line for this player's device and pad family. See `Input::hint`.
    pub fn hint(&self, template: &str) -> String {
        self.input.hint_for(template, self.device(), self.pad_family())
    }

    /// Formats a hint line into `out` for this player without allocating. See `Input::write_hint`.
    pub fn write_hint(&self, template: &str, out: &mut impl std::fmt::Write) {
        self.input.write_hint_for(template, self.device(), self.pad_family(), out);
    }

    /// Clears `buf`, formats a hint line for this player without allocating, and returns the slice.
    pub fn hint_into<'b, const N: usize>(&self, template: &str, buf: &'b mut StackStr<N>) -> &'b str {
        buf.clear();
        self.write_hint(template, buf);
        buf.as_str()
    }
}

#[cfg(feature = "debug-overlay")]
impl Input {
    /// Wheel movement in lines, up positive. Only the debug panel reads it.
    pub fn scroll(&mut self, lines: f32) {
        if lines.is_finite() {
            self.wheel += lines;
        }
    }

    /// Withholds pending typed text from the game (called when the debug panel claims typing).
    #[doc(hidden)]
    pub fn withhold_text(&mut self) {
        self.text_latch.clear();
    }

    #[doc(hidden)]
    pub fn nothing_withheld(&self) -> bool {
        self.withheld.is_empty()
    }

    /// Has a key or button that the game saw held in its last tick been let go since? The
    /// next tick reports it as released. For the engine's pin of a film, which says so while
    /// no tick runs.
    #[doc(hidden)]
    pub fn let_go_since_tick(&self) -> bool {
        !self.merged.down.and(self.release_latch).is_empty()
    }

    /// Did the window lose focus since the last tick? The next tick's `focus_lost` is true.
    #[doc(hidden)]
    pub fn focus_lost_since_tick(&self) -> bool {
        self.release_latch.get(FOCUS_LOST)
    }

    /// Takes everything the panel would see and claims none of it.
    #[doc(hidden)]
    pub fn flush_for_panel(&mut self) {
        let _ = self.take_for_panel(|_, _| false);
    }

    /// Offers each press since the last displayed frame to `claim`, once, and withholds from the
    /// game those it claims. A press left to the game stays latched for the next tick, also
    /// while paused, and does not hide a later press of the same button from the panel; if the
    /// panel claims that one, the latch, which is one bit a button, goes with it.
    #[doc(hidden)]
    pub fn take_for_panel(&mut self, mut claim: impl FnMut(Press, Vec2) -> bool) -> Glance {
        let fresh = self.frame_press;
        for id in (0..128u8).filter(|&id| fresh.get(id)) {
            if claim(Press::of_id(id), self.mouse_window) {
                self.withheld.set(id, true);
            }
        }
        self.drop_withheld();
        Glance {
            raw: self.raw,
            pressed: fresh,
            mouse: self.cursor_inside.then_some(self.mouse_window),
            wheel: std::mem::take(&mut self.wheel),
            typed: std::mem::take(&mut self.typed),
        }
    }
}

#[cfg(not(feature = "debug-overlay"))]
impl Input {
    /// Does nothing: only the debug panel reads the wheel, and it is not built.
    pub fn scroll(&mut self, _lines: f32) {}
}

#[cfg(feature = "debug-overlay")]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum Press {
    Key(Key),
    Mouse { left: bool },
    Pad,
}

#[cfg(feature = "debug-overlay")]
impl Press {
    fn of_id(id: u8) -> Press {
        if is_pad(id) {
            Press::Pad
        } else if id >= MouseButton::Left as u8 {
            Press::Mouse { left: id == MouseButton::Left as u8 }
        } else {
            Press::Key(ALL_KEYS[id as usize])
        }
    }
}

#[cfg(feature = "debug-overlay")]
#[derive(Default)]
#[doc(hidden)]
pub struct Glance {
    raw: Bits,
    pressed: Bits,
    pub mouse: Option<Vec2>,
    pub wheel: f32,
    pub typed: StackStr<16>,
}

#[cfg(feature = "debug-overlay")]
impl Glance {
    pub fn down(&self, b: impl Into<Button>) -> bool {
        self.raw.get(b.into().id())
    }
    pub fn pressed(&self, b: impl Into<Button>) -> bool {
        self.pressed.get(b.into().id())
    }
}

/// The input of the last ticks played, in a ring of fixed size (`Input::keep_history`).
struct FrameRing {
    /// The frame of tick `t` is at `t % len`.
    frames: Vec<InputFrame>,
    /// The ticks held: `oldest` up to, not including, `next`.
    oldest: u64,
    next: u64,
}

impl FrameRing {
    /// Adds the input of `tick`. A tick already held means time was turned back (a restore):
    /// the frames after it belonged to a future that no longer happens and are dropped. A
    /// tick that does not follow on starts the ring afresh.
    fn record(&mut self, tick: u64, frame: InputFrame) {
        if tick > self.next || tick < self.oldest {
            self.oldest = tick;
        }
        self.next = tick + 1;
        self.oldest = self.oldest.max(self.next.saturating_sub(self.frames.len() as u64));
        let n = self.frames.len() as u64;
        self.frames[(tick % n) as usize] = frame;
    }
}

/// Recorded input for one actor to be driven by: an echo (SPEC 16.1, 15.4). Made by
/// `Input::track` from the input kept of the ticks played, or from frames with `new`,
/// and given to an actor with `Actors::set_input`. The frames are shared, so copying a
/// track, as every snapshot of an actor driven by one does, copies a pointer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputTrack {
    frames: Arc<[InputFrame]>,
    looped: bool,
}

impl InputTrack {
    /// A track of these frames, one per tick, played once.
    pub fn new(frames: &[InputFrame]) -> InputTrack {
        InputTrack { frames: frames.iter().map(|f| f.known()).collect(), looped: false }
    }

    /// Starts again from its first frame when it ends, instead of going empty.
    pub fn looped(mut self, on: bool) -> InputTrack {
        self.looped = on;
        self
    }

    pub fn is_looped(&self) -> bool {
        self.looped
    }

    /// Its length in ticks.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn frames(&self) -> &[InputFrame] {
        &self.frames
    }

    /// The frame of the actor's tick `at`, counted from when it was given the track:
    /// nothing held once a track that does not loop has ended.
    pub fn frame(&self, at: u32) -> InputFrame {
        let n = self.frames.len();
        match at as usize {
            _ if n == 0 => InputFrame::default(),
            i if self.looped => self.frames[i % n],
            i => self.frames.get(i).copied().unwrap_or_default(),
        }
    }

    /// Converts this input track into its World Save representation.
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> InputTrackSave {
        InputTrackSave { frames: self.frames.iter().map(InputFrame::to_save).collect(), looped: self.looped }
    }

    /// Reconstructs an [`InputTrack`] from its World Save representation.
    #[cfg(feature = "save")]
    pub fn from_save(save: &InputTrackSave) -> InputTrack {
        let frames: Vec<InputFrame> = save.frames.iter().map(InputFrame::from_save).collect();
        InputTrack::new(&frames).looped(save.looped)
    }
}

/// The input of a stretch of ticks, one `InputFrame` per tick, with the tick it starts at
/// and the state the engine's random generator was in then. Played back into a game that
/// is in the state the recording started from, it makes the game do the same again.
///
/// Its ticks are ticks played (`Time::played`), which a rewind the game asks for does not
/// turn back, so a session with such rewinds replays like any other.
///
/// Beside the frames it keeps the text typed in each tick (`record_text`) and whether
/// hit-stop was off while it was recorded (`set_hitstop_enabled`).
///
/// `Engine::record_input` fills one and `Engine::play_input` plays one. `save` and `load`
/// keep it in a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputLog {
    start: u64,
    /// The generator's state at `start`. `None` once the log's beginning was cut off.
    seed: Option<u64>,
    hitstop_off: bool,
    frames: Vec<InputFrame>,
    text: TextStream,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct TextStream {
    bytes: String,
    ends: Vec<TextEnd>,
    lost_from: Option<u64>,
}

#[derive(Copy, Clone, Debug, PartialEq)]
struct TextEnd {
    tick: u64,
    end: usize,
}

impl TextStream {
    fn at(&self, tick: u64) -> &str {
        let Ok(i) = self.ends.binary_search_by_key(&tick, |e| e.tick) else { return "" };
        &self.bytes[i.checked_sub(1).map_or(0, |before| self.ends[before].end)..self.ends[i].end]
    }

    fn truncate_from(&mut self, tick: u64) {
        if self.lost_from.is_some_and(|lost| lost >= tick) {
            self.lost_from = None;
        }
        if self.ends.last().is_none_or(|e| e.tick < tick) {
            return;
        }
        self.ends.truncate(self.ends.partition_point(|e| e.tick < tick));
        self.bytes.truncate(self.ends.last().map_or(0, |e| e.end));
    }

    fn drain_before(&mut self, tick: u64) {
        if let Some(lost) = &mut self.lost_from {
            *lost = (*lost).max(tick);
        }
        let n = self.ends.partition_point(|e| e.tick < tick);
        let Some(cut) = n.checked_sub(1).map(|last| self.ends[last].end) else { return };
        self.ends.drain(..n);
        self.bytes.drain(..cut);
        for e in &mut self.ends {
            e.end -= cut;
        }
    }

    fn clear(&mut self) {
        self.bytes.clear();
        self.ends.clear();
        self.lost_from = None;
    }

    fn encode(&self, start: u64, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.ends.len() as u32).to_le_bytes());
        let mut from = 0;
        for e in &self.ends {
            out.extend_from_slice(&((e.tick - start) as u32).to_le_bytes());
            out.extend_from_slice(&((e.end - from) as u32).to_le_bytes());
            out.extend_from_slice(&self.bytes.as_bytes()[from..e.end]);
            from = e.end;
        }
    }

    fn decode(bytes: &[u8], start: u64, ticks: u64) -> Result<(TextStream, usize), String> {
        let cut = || not_a_log("it ends in the middle of its typed text");
        let u32_at = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(cut);
        let entries = u32_at(0)?;
        if entries == 0 {
            return Err(not_a_log("it claims typed text it does not hold"));
        }
        let mut text = TextStream::default();
        let mut at = 4;
        for _ in 0..entries {
            let (offset, len) = (u32_at(at)? as u64, u32_at(at + 4)? as usize);
            let in_log = (offset < ticks).then(|| start + offset);
            let Some(tick) = in_log.filter(|&tick| text.ends.last().is_none_or(|before| before.tick < tick)) else {
                return Err(not_a_log("typed text is out of tick order"));
            };
            if len == 0 {
                return Err(not_a_log("a tick of typed text is empty"));
            }
            if len > MAX_TICK_TEXT {
                return Err(cannot_play(format_args!("a tick holds {len} bytes of typed text and this engine takes at most {MAX_TICK_TEXT}")));
            }
            if text.bytes.len() + len > MAX_LOG_TEXT {
                return Err(cannot_play(format_args!("its typed text comes to more than {MAX_LOG_TEXT} bytes, the most this engine takes")));
            }
            let entry = bytes.get(at + 8..at + 8 + len).ok_or_else(cut)?;
            text.bytes.push_str(std::str::from_utf8(entry).map_err(|_| not_a_log("typed text is not UTF-8"))?);
            text.ends.push(TextEnd { tick, end: text.bytes.len() });
            at += 8 + len;
        }
        Ok((text, at))
    }
}

const LOG_MAGIC: &[u8; 8] = b"VLINPUT2";
const OLD_LOG_MAGIC: &[u8; 8] = b"VLINPUT1";
const HEADER_BYTES: usize = 40;
const FRAME_BYTES: usize = std::mem::size_of::<InputFrame>();
const RUN_BYTES: usize = 4 + FRAME_BYTES;

const FLAG_SEED: u32 = 1;
const FLAG_TEXT: u32 = 2;
const FLAG_HITSTOP_OFF: u32 = 4;

const MAX_LOG_TICKS: usize = (1 << 30) / FRAME_BYTES;
const MAX_TICK_TEXT: usize = 1024;
const MAX_LOG_TEXT: usize = 1 << 20;

fn checked_runs(bytes: &[u8], count: u64) -> Result<&[u8], String> {
    let (mut at, mut ticks) = (0, 0);
    while ticks < count {
        let Some(run) = bytes.get(at..at + RUN_BYTES) else {
            return Err(not_a_log("it ends in the middle of a frame"));
        };
        let (ticks_in_run, frame) = run.split_at(4);
        let ticks_in_run = u32::from_le_bytes(ticks_in_run.try_into().unwrap()) as u64;
        if ticks_in_run == 0 || ticks + ticks_in_run > count {
            return Err(not_a_log("a run of frames has an impossible length"));
        }
        if !bytemuck::pod_read_unaligned::<InputFrame>(frame).only_known_bits() {
            return Err(cannot_play("a frame holds input this engine does not have"));
        }
        ticks += ticks_in_run;
        at += RUN_BYTES;
    }
    Ok(&bytes[..at])
}

fn not_a_log(why: impl std::fmt::Display) -> String {
    format!("not an input log: {why}")
}

fn cannot_play(why: impl std::fmt::Display) -> String {
    format!("not an input log this engine can play: {why}")
}

impl InputLog {
    /// An empty log with room for `ticks` frames before it has to grow.
    pub fn with_capacity(ticks: usize) -> InputLog {
        InputLog { frames: Vec::with_capacity(ticks), ..InputLog::default() }
    }

    /// An empty log anchored at `start_tick` (e.g. an immediate bug report with no trailing input).
    #[doc(hidden)]
    pub fn empty_at(start_tick: u64) -> InputLog {
        InputLog { start: start_tick, ..InputLog::default() }
    }

    /// The tick of the first frame.
    pub fn start_tick(&self) -> u64 {
        self.start
    }

    /// One past the tick of the last frame.
    pub fn end_tick(&self) -> u64 {
        self.start + self.frames.len() as u64
    }

    /// The random generator's state when the first frame was recorded (`Rng::state`).
    /// `None` for an empty log and for one whose beginning was cut off with `forget_before`.
    pub fn seed(&self) -> Option<u64> {
        self.seed
    }

    /// The number of ticks recorded.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// The input of one tick, if the log covers it.
    pub fn get(&self, tick: u64) -> Option<&InputFrame> {
        self.frames.get(usize::try_from(tick.checked_sub(self.start)?).ok()?)
    }

    /// Adds the input of `tick`. A tick the log already holds means time was turned back:
    /// the frames from that tick on belonged to a future that no longer happens, and are
    /// replaced, with their text. A tick that does not follow on from the log starts it
    /// afresh there, with `rng_state` as its seed. A full log, a gibibyte of frames
    /// (4,628,197 ticks, 21.4 hours at 60 a second), takes no tick past its end and says so
    /// in `error`. Tick `u64::MAX` is not recorded: a log ends one past its last tick, and
    /// no tick is past that one.
    pub fn record(&mut self, tick: u64, rng_state: u64, frame: InputFrame) {
        if tick == u64::MAX || (self.is_full() && tick >= self.end_tick()) {
            return;
        }
        if self.frames.is_empty() || tick < self.start || tick > self.end_tick() {
            self.frames.clear();
            self.text.clear();
            (self.start, self.seed) = (tick, Some(rng_state));
        } else {
            self.frames.truncate((tick - self.start) as usize);
            self.text.truncate_from(tick);
        }
        self.frames.push(frame.known());
    }

    /// Sets the text typed in `tick`, which must be the tick `record` took last: any other
    /// tick is ignored. It replaces what the tick had, and empty text leaves it with none.
    /// A tick holds at most 1024 bytes: longer text is cut after the last whole character
    /// that fits. A log holds at most 1 MiB of text: text past that is cut the same way,
    /// and `error` says from which tick text was lost.
    pub fn record_text(&mut self, tick: u64, text: &str) {
        if self.frames.is_empty() || tick != self.end_tick() - 1 {
            return;
        }
        self.text.truncate_from(tick);
        let text = &text[..text.floor_char_boundary(MAX_TICK_TEXT)];
        let kept = &text[..text.floor_char_boundary(MAX_LOG_TEXT - self.text.bytes.len())];
        if kept.len() < text.len() {
            self.text.lost_from.get_or_insert(tick);
        }
        if !kept.is_empty() {
            self.text.bytes.push_str(kept);
            self.text.ends.push(TextEnd { tick, end: self.text.bytes.len() });
        }
    }

    /// The text typed in one tick. Empty for a tick that typed nothing or that the log does
    /// not cover.
    pub fn text_at(&self, tick: u64) -> &str {
        self.text.at(tick)
    }

    fn is_full(&self) -> bool {
        self.frames.len() >= MAX_LOG_TICKS
    }

    /// Why the log does not hold all the input recorded into it, if it may not: it is full
    /// and takes no tick past its end, or its typed text was cut. `None` once cuts from the
    /// end leave it short of full and drop the ticks whose text was cut, or it is cleared.
    pub fn error(&self) -> Option<String> {
        let ticks = self.is_full().then(|| {
            let hours = MAX_LOG_TICKS as f64 / (60.0 * 60.0 * 60.0);
            format!("the input log is full at {MAX_LOG_TICKS} ticks ({hours:.1} hours at 60 a second) and records no tick from {} on", self.end_tick())
        });
        let text = self.text.lost_from.map(|tick| format!("the input log holds at most {MAX_LOG_TEXT} bytes of typed text, so text typed from tick {tick} on was cut"));
        match (ticks, text) {
            (Some(ticks), Some(text)) => Some(format!("{ticks}; {text}")),
            (one, other) => one.or(other),
        }
    }

    /// Says whether hit-stop was on while the log was recorded. A new log says it was.
    pub fn set_hitstop_enabled(&mut self, on: bool) {
        self.hitstop_off = !on;
    }

    /// Was hit-stop on while the log was recorded? A replay must run with the same setting
    /// to play the same ticks.
    pub fn hitstop_enabled(&self) -> bool {
        !self.hitstop_off
    }

    /// Drops the frames from `tick` on, with their text, so that the log ends there: a
    /// future that no longer happens.
    pub fn drop_from(&mut self, tick: u64) {
        self.frames.truncate(tick.saturating_sub(self.start) as usize);
        self.text.truncate_from(tick);
    }

    /// Empties the log and keeps its room: it is then equal to a new one.
    #[doc(hidden)]
    pub fn clear(&mut self) {
        self.frames.clear();
        self.text.clear();
        self.start = 0;
        self.seed = None;
        self.hitstop_off = false;
    }

    /// Drops the frames before `tick`, with their text, advancing `start_tick` cleanly and
    /// leaving frames `>= tick` intact. The generator state kept with the log belonged to
    /// the old start and is cleared: a log cut this way replays from a `Snapshot` or
    /// `WorldSave` checkpoint, which brings its own generator state.
    pub fn drop_before(&mut self, tick: u64) {
        let n = (tick.saturating_sub(self.start) as usize).min(self.frames.len());
        if n > 0 {
            self.frames.drain(..n);
            self.start += n as u64;
            self.seed = None;
            self.text.drain_before(self.start);
        }
    }

    /// Alias for [`InputLog::drop_before`]: drops frames before `tick` and clears the old seed.
    pub fn forget_before(&mut self, tick: u64) {
        self.drop_before(tick);
    }

    /// Drops the frames before `tick` and gives the log `seed`, the generator's state at
    /// `tick`: the log becomes one recorded from `tick` on.
    #[doc(hidden)]
    pub fn start_at(&mut self, tick: u64, seed: Option<u64>) {
        self.forget_before(tick);
        self.seed = seed;
    }

    /// The log as bytes: a header, then runs of frames with the same bytes, then the typed
    /// text if there is any. Held keys make long runs.
    pub fn to_bytes(&self) -> Vec<u8> {
        let has_text = !self.text.ends.is_empty();
        let flags = if self.seed.is_some() { FLAG_SEED } else { 0 } | if has_text { FLAG_TEXT } else { 0 } | if self.hitstop_off { FLAG_HITSTOP_OFF } else { 0 };
        let mut out = Vec::new();
        out.extend_from_slice(LOG_MAGIC);
        out.extend_from_slice(&(FRAME_BYTES as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        for n in [self.start, self.seed.unwrap_or(0), self.frames.len() as u64] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        let mut i = 0;
        while i < self.frames.len() {
            // By bytes, not `==`: `-0.0 == 0.0` would replay a tick with the other sign, and
            // a frame holding a NaN equals nothing, not even itself.
            let first = bytemuck::bytes_of(&self.frames[i]);
            let run = self.frames[i..].iter().take_while(|f| bytemuck::bytes_of(*f) == first).count();
            out.extend_from_slice(&(run as u32).to_le_bytes());
            out.extend_from_slice(first);
            i += run;
        }
        if has_text {
            self.text.encode(self.start, &mut out);
        }
        out
    }

    /// Reads a log from the bytes `to_bytes` wrote. The error says whether the bytes are no
    /// input log, or an input log this engine cannot play, and why.
    pub fn from_bytes(bytes: &[u8]) -> Result<InputLog, String> {
        if bytes.starts_with(OLD_LOG_MAGIC) {
            return Err(cannot_play("it was recorded before players were told apart (VLINPUT1); record it again"));
        }
        if !bytes.starts_with(LOG_MAGIC) {
            return Err(not_a_log("the file does not start with VLINPUT2"));
        }
        if bytes.len() < HEADER_BYTES {
            return Err(not_a_log("it ends in the middle of its header"));
        }
        let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let u64_at = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
        let (frame_bytes, flags) = (u32_at(8), u32_at(12));
        if frame_bytes as usize != FRAME_BYTES {
            return Err(cannot_play(format_args!("its input frames are {frame_bytes} bytes and this engine's are {FRAME_BYTES}")));
        }
        if flags & !(FLAG_SEED | FLAG_TEXT | FLAG_HITSTOP_OFF) != 0 {
            return Err(cannot_play(format_args!("it uses features this engine does not have (flags {flags:#x})")));
        }
        let (start, seed, count) = (u64_at(16), u64_at(24), u64_at(32));
        if flags & FLAG_SEED == 0 && seed != 0 {
            return Err(not_a_log("its header holds a seed it says it does not have"));
        }
        if count > MAX_LOG_TICKS as u64 || start.checked_add(count).is_none() {
            return Err(not_a_log("it claims more ticks than a log can hold"));
        }
        let runs = checked_runs(&bytes[HEADER_BYTES..], count)?;
        let mut frames = Vec::with_capacity(count as usize);
        for run in runs.chunks_exact(RUN_BYTES) {
            let (ticks, frame) = run.split_at(4);
            frames.extend(std::iter::repeat_n(bytemuck::pod_read_unaligned::<InputFrame>(frame), u32::from_le_bytes(ticks.try_into().unwrap()) as usize));
        }
        let mut at = HEADER_BYTES + runs.len();
        let text = if flags & FLAG_TEXT != 0 {
            let (text, taken) = TextStream::decode(&bytes[at..], start, count)?;
            at += taken;
            text
        } else {
            TextStream::default()
        };
        if at != bytes.len() {
            return Err(not_a_log("it has bytes after its end"));
        }
        Ok(InputLog { start, seed: (flags & FLAG_SEED != 0).then_some(seed), hitstop_off: flags & FLAG_HITSTOP_OFF != 0, frames, text })
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        std::fs::write(path, self.to_bytes()).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn load(path: impl AsRef<Path>) -> Result<InputLog, String> {
        let path = path.as_ref();
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        InputLog::from_bytes(&bytes).map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_remembers_what_was_held_when_it_came() {
        let mut input = Input::default();
        input.set_key(Key::Alt, true);
        input.end_frame();
        input.set_key(Key::Enter, true);
        input.set_key(Key::Enter, false);
        input.set_key(Key::Alt, false);
        assert!(input.frame_pressed_while(Key::Enter, Key::Alt), "Alt held across a frame, both let go before the next");
        input.end_frame();
        input.set_key(Key::Alt, true);
        input.set_key(Key::Alt, false);
        input.set_key(Key::Enter, true);
        assert!(!input.frame_pressed_while(Key::Enter, Key::Alt), "Alt let go before Enter went down");
        input.set_key(Key::Enter, false);
        input.set_key(Key::Alt, true);
        input.set_key(Key::Enter, true);
        assert!(input.frame_pressed_while(Key::Enter, Key::Alt), "a second press in the frame, with Alt down");
    }

    #[test]
    fn a_withheld_key_is_hidden_in_a_lean_build() {
        let mut input = Input::default();
        input.set_key(Key::Enter, true);
        input.withhold(Key::Enter);
        assert!(!input.frame_pressed(Key::Enter), "no later hotkey sees the press");
        input.begin_tick();
        assert!(!input.key_pressed(Key::Enter) && !input.key_down(Key::Enter));
        input.set_key(Key::Enter, false);
        input.begin_tick();
        assert!(!input.key_released(Key::Enter), "the game never saw it pressed, so it sees no release");
        input.set_key(Key::Enter, true);
        input.begin_tick();
        assert!(input.key_pressed(Key::Enter) && input.key_down(Key::Enter), "the next press is the game's");
    }

    #[test]
    fn actions_and_axes_follow_what_they_are_bound_to() {
        let mut input = Input::default();
        input.bind("jump", [Key::Space, Key::Up]);
        input.bind("fire", [MouseButton::Left]);
        input.bind_axis("move", Key::A, Key::D);
        input.bind_axis("move", Key::Left, Key::Right);
        assert!(input.has_action("jump") && !input.has_action("crouch"));
        assert!(!input.down("crouch") && input.value("crouch") == 0.0, "an unbound action is never held");

        input.set_key(Key::Up, true);
        input.set_key(Key::D, true);
        input.set_mouse_button(MouseButton::Left, true);
        input.begin_tick();
        assert!(input.down("jump") && input.pressed("jump") && !input.released("jump"));
        assert!(input.down("fire") && input.pressed("fire") && input.value("fire") == 1.0);
        assert!(input.value("move") == 1.0 && input.down("move") && input.pressed("move"));
        // Held: no longer `pressed`. Both directions of an axis cancel; two to one side are still 1.
        input.set_key(Key::Left, true);
        input.begin_tick();
        assert!(input.down("jump") && !input.pressed("jump"));
        assert_eq!(input.value("move"), 0.0);
        input.set_key(Key::Left, false);
        input.set_key(Key::Right, true);
        input.set_key(Key::Up, false);
        input.begin_tick();
        assert_eq!(input.value("move"), 1.0);
        assert!(!input.down("jump") && input.released("jump"));
        input.unbind("jump");
        assert!(!input.has_action("jump") && !input.released("jump"));
    }

    #[test]
    fn pad_buttons_and_sticks_bind_to_actions_like_keys() {
        let mut input = Input::default();
        input.bind("jump", [Key::Space]);
        input.bind("jump", [PadButton::South]);
        input.bind_axis("move", Key::A, Key::D);
        input.bind_axis("move", PadButton::DPadLeft, PadButton::DPadRight);
        input.bind_pad_axis("move", PadAxis::LeftX);
        input.bind_pad_axis("aim", PadAxis::RightY);

        input.set_pad_button(PadButton::South, true);
        input.set_pad_axis(PadAxis::LeftX, 0.5);
        input.set_pad_axis(PadAxis::RightY, -0.25);
        assert_eq!(input.value("move"), 0.0, "nothing is seen before the tick begins");
        input.begin_tick();
        assert!(input.down("jump") && input.pressed("jump") && input.pad_pressed(PadButton::South) && !input.key_down(Key::Space));
        assert_eq!((input.value("move"), input.pad_axis(PadAxis::LeftX), input.value("aim")), (0.5, 0.5, -0.25));
        assert!(input.down("move") && !input.pressed("move"), "a stick is held, but it has no press");
        // A key and the stick add up, and stay within -1 to 1. The d-pad counts like keys.
        input.set_key(Key::D, true);
        input.begin_tick();
        assert_eq!(input.value("move"), 1.0);
        input.set_key(Key::D, false);
        input.set_pad_button(PadButton::DPadLeft, true);
        input.set_pad_axis(PadAxis::LeftX, 5.0);
        input.begin_tick();
        assert_eq!((input.pad_axis(PadAxis::LeftX), input.value("move")), (1.0, 0.0), "an amount beyond 1 is brought to 1");
        assert!(input.pressed("move"), "the d-pad is a button");
        // The frame carries the sticks; unplugging lets go of everything.
        let frame = input.frame();
        assert!(frame.pad_down(PadButton::South) && frame.pad_axis(PadAxis::RightY) == -0.25);
        input.release_pad();
        input.set_pad_axis(PadAxis::RightX, f32::NAN);
        input.begin_tick();
        assert!(!input.down("jump") && input.released("jump") && input.value("move") == 0.0 && input.pad_axis(PadAxis::RightX) == 0.0);
        input.set_frame(&frame);
        assert_eq!((input.value("move"), input.value("aim"), input.down("jump")), (0.0, -0.25, true));
    }

    #[test]
    fn a_frame_carries_a_tick_of_input_from_one_input_to_another() {
        let mut live = Input::default();
        live.set_key(Key::J, true);
        live.mouse_world = Vec2::new(12.0, 34.0);
        live.begin_tick();
        let frame = live.frame();
        assert!(frame.key_down(Key::J) && frame.key_pressed(Key::J) && !frame.key_down(Key::A) && frame.mouse_world() == Vec2::new(12.0, 34.0));

        let mut replayed = Input::default();
        replayed.bind("dig", [Key::J]);
        // The keyboard says something else; the frame wins, and the stray press is dropped.
        replayed.set_key(Key::A, true);
        replayed.set_frame(&frame);
        assert!(replayed.pressed("dig") && !replayed.key_down(Key::A) && replayed.mouse_world == Vec2::new(12.0, 34.0));
        assert_eq!(replayed.frame(), frame);
        replayed.begin_tick();
        assert!(!replayed.key_pressed(Key::A) && replayed.key_down(Key::A), "A is still held, but its press was during the replay");
    }

    #[test]
    fn a_log_keeps_one_frame_per_tick_and_survives_a_file() {
        let frame = |key: Key| {
            let mut input = Input::default();
            input.set_key(key, true);
            input.begin_tick();
            input.frame()
        };
        let (a, d) = (frame(Key::A), frame(Key::D));
        let mut log = InputLog::with_capacity(16);
        assert!(log.is_empty() && log.get(0).is_none());
        for tick in 100..110 {
            log.record(tick, 77, if tick < 106 { a } else { d });
        }
        assert_eq!((log.start_tick(), log.end_tick(), log.len(), log.seed()), (100, 110, 10, Some(77)));
        assert_eq!((log.get(99), log.get(100), log.get(106), log.get(110)), (None, Some(&a), Some(&d), None));
        // Time was turned back to tick 103 and went another way.
        log.record(103, 5, d);
        assert_eq!((log.end_tick(), log.get(103), log.get(104), log.seed()), (104, Some(&d), None, Some(77)));

        // Two runs of equal frames: a header and two entries.
        let bytes = log.to_bytes();
        assert_eq!(bytes.len(), 40 + 2 * (4 + 232));
        assert_eq!(InputLog::from_bytes(&bytes), Ok(log.clone()));
        assert!(InputLog::from_bytes(&bytes[..bytes.len() - 1]).is_err() && InputLog::from_bytes(b"something else entirely, and long enough").is_err());
        // A tick that does not follow on starts the log afresh.
        log.record(500, 9, a);
        assert_eq!((log.start_tick(), log.len(), log.seed()), (500, 1, Some(9)));
        // Cutting the beginning off takes the generator state with it, also through a file.
        for tick in 501..510 {
            log.record(tick, 9, d);
        }
        log.drop_before(505);
        assert_eq!((log.start_tick(), log.len(), log.seed(), log.get(504), log.get(505)), (505, 5, None, None, Some(&d)));
        assert_eq!(InputLog::from_bytes(&log.to_bytes()), Ok(log.clone()));
        log.forget_before(9999);
        assert!(log.is_empty() && log.start_tick() == 510);
    }

    #[test]
    fn the_device_in_use_follows_what_the_player_touched_last() {
        let mut input = Input::default();
        assert_eq!(input.device(), InputDevice::Keyboard, "the keyboard until a pad is used");
        input.set_pad_button(PadButton::South, true);
        assert_eq!(input.device(), InputDevice::Gamepad);
        // Letting go is not using: a key released, or a pad button released, changes nothing.
        input.set_key(Key::Space, false);
        input.set_pad_button(PadButton::South, false);
        assert_eq!(input.device(), InputDevice::Gamepad);
        input.set_mouse_button(MouseButton::Left, true);
        assert_eq!(input.device(), InputDevice::Keyboard);
        // A stick drifting, or resting part way, is not using it; pushed past half way is.
        input.set_pad_axis(PadAxis::LeftX, 0.3);
        assert_eq!(input.device(), InputDevice::Keyboard);
        input.set_pad_axis(PadAxis::LeftX, -0.8);
        assert_eq!(input.device(), InputDevice::Gamepad);
        // Held there while the keyboard is used, the stick does not take the prompts back.
        input.set_key(Key::D, true);
        input.set_pad_axis(PadAxis::LeftX, -0.9);
        assert_eq!(input.device(), InputDevice::Keyboard);
        input.set_device(InputDevice::Gamepad);
        assert_eq!(input.device(), InputDevice::Gamepad);
        // The device is not in a frame: a replayed tick does not change it.
        input.set_frame(&InputFrame::default());
        assert_eq!(input.device(), InputDevice::Gamepad);
    }

    #[test]
    fn labels_name_the_controls_of_the_device_in_use() {
        let mut input = Input::default();
        input.bind_axis("move", Key::A, Key::D);
        input.bind_axis("move", Key::Left, Key::Right);
        input.bind_pad_axis("move", PadAxis::LeftX);
        input.bind_axis("move", PadButton::DPadLeft, PadButton::DPadRight);
        input.bind_axis("climb", PadButton::DPadUp, PadButton::DPadDown);
        input.bind("jump", [Key::Space, Key::W]);
        input.bind("jump", [PadButton::South]);
        input.bind("dig", [MouseButton::Right]);
        input.bind("dig", [Key::J]);
        input.bind("dig", [PadButton::West]);
        input.bind("menu", [PadButton::Start]);
        input.bind("quit", [Key::Escape]);

        use InputDevice::{Gamepad, Keyboard};
        let shown = |a: &str, d: InputDevice| input.label_on(a, d).map(|l| l.to_string());
        assert_eq!(shown("move", Keyboard).as_deref(), Some("A/D"), "the first pair bound");
        assert_eq!(shown("move", Gamepad).as_deref(), Some("LS"), "a stick before the d-pad");
        assert_eq!(shown("climb", Gamepad).as_deref(), Some("DPAD"));
        assert_eq!(shown("jump", Keyboard).as_deref(), Some("SPACE"));
        assert_eq!(shown("jump", Gamepad).as_deref(), Some("A"));
        assert_eq!(shown("dig", Keyboard).as_deref(), Some("RMB"), "a mouse button counts as the keyboard's");
        assert_eq!(shown("dig", Gamepad).as_deref(), Some("X"));
        assert_eq!((shown("quit", Gamepad), shown("menu", Keyboard), shown("fly", Keyboard)), (None, None, None));
        assert!(input.bound_on_pad("menu") && input.bound_on_pad("move") && !input.bound_on_pad("quit"));

        // A line follows the device in use, falls back to the other device, and leaves a
        // name that was never bound as written.
        let line = "{move} MOVE  {jump} JUMP  {dig} DIG  {quit} QUIT  {fly} FLY";
        assert_eq!(input.hint(line), "A/D MOVE  SPACE JUMP  RMB DIG  ESC QUIT  {fly} FLY");
        input.set_pad_button(PadButton::South, true);
        assert_eq!(input.label("jump"), Some(Label::One("A")));
        assert_eq!(input.hint(line), "LS MOVE  A JUMP  X DIG  ESC QUIT  {fly} FLY");
        assert_eq!(input.hint_on("PRESS {jump}", Keyboard), "PRESS SPACE");
        assert_eq!(input.hint("no braces, an { unclosed one"), "no braces, an { unclosed one");

        // Every key, button, stick and trigger has a name the built-in font can draw.
        let drawable = |s: &str| !s.is_empty() && s.chars().all(|c| (' '..='_').contains(&c));
        assert!(KEY_LABELS.iter().chain(PAD_LABELS_BY_FAMILY.iter().flatten()).chain(&MOUSE_LABELS).all(|s| drawable(s)));
        assert_eq!((Key::F12.label(), PadButton::DPadRight.label(), MouseButton::Middle.label()), ("F12", "DPAD RIGHT", "MMB"));
        assert_eq!((PadButton::R2.label(), PadAxis::RightY.label(), Button::from(Key::Escape).label()), ("RT", "RS", "ESC"));
    }

    #[test]
    fn a_tap_between_two_ticks_is_still_seen_once() {
        let mut input = Input::default();
        input.set_key(Key::Space, true);
        input.set_key(Key::Space, false);
        input.begin_tick();
        assert!(input.key_pressed(Key::Space) && input.key_down(Key::Space) && input.key_released(Key::Space));
        input.begin_tick();
        assert!(!input.key_pressed(Key::Space) && !input.key_down(Key::Space) && !input.key_released(Key::Space));
    }

    #[test]
    fn held_keys_report_pressed_for_one_tick_only() {
        let mut input = Input::default();
        input.set_key(Key::D, true);
        input.set_mouse_button(MouseButton::Left, true);
        input.begin_tick();
        assert!(input.key_pressed(Key::D) && input.mouse_pressed(MouseButton::Left));
        assert_eq!(input.axis(Key::A, Key::D), 1.0);
        input.begin_tick();
        assert!(input.key_down(Key::D) && !input.key_pressed(Key::D));
        assert!(input.mouse_down(MouseButton::Left) && !input.mouse_pressed(MouseButton::Left));
    }

    #[test]
    fn losing_focus_lets_go_of_keys_and_mouse_buttons_but_not_the_pad() {
        let mut input = Input::default();
        input.set_key(Key::D, true);
        input.set_mouse_button(MouseButton::Left, true);
        input.set_pad_button(PadButton::South, true);
        input.begin_tick();
        input.release_keyboard_and_mouse();
        input.begin_tick();
        assert!(!input.key_down(Key::D) && input.key_released(Key::D));
        assert!(!input.mouse_down(MouseButton::Left) && input.mouse_released(MouseButton::Left));
        assert!(input.pad_down(PadButton::South) && !input.pad_released(PadButton::South), "a pad keeps reporting while the window is in the background");
    }

    #[test]
    fn a_tick_says_when_its_releases_came_from_the_window_losing_focus() {
        let mut input = Input::default();
        input.set_key(Key::Space, true);
        input.begin_tick();
        assert!(!input.focus_lost());
        input.lose_focus();
        input.begin_tick();
        assert!(input.key_released(Key::Space) && input.focus_lost(), "the release and its cause arrive in one tick");
        let lost = input.frame();
        input.begin_tick();
        assert!(!input.focus_lost(), "for one tick");

        input.set_key(Key::Space, true);
        input.begin_tick();
        input.set_key(Key::Space, false);
        input.begin_tick();
        assert!(input.key_released(Key::Space) && !input.focus_lost(), "the player let go");
        input.release_keyboard_and_mouse();
        input.begin_tick();
        assert!(!input.focus_lost(), "letting go of the keys alone is not a loss of focus");

        input.set_frame(&lost);
        assert!(input.key_released(Key::Space) && input.focus_lost(), "a replayed tick says it too");
        assert!(!input.key_down(Key::Space) && !input.mouse_down(MouseButton::Left) && !input.pad_down(PadButton::South));
    }

    #[cfg(feature = "debug-overlay")]
    #[test]
    fn a_press_offered_to_the_panel_says_which_key_it_was_and_a_claimed_one_is_withheld() {
        let mut input = Input::default();
        input.set_key(Key::Delete, true);
        input.set_key(Key::Space, true);
        let mut offered = Vec::new();
        let glance = input.take_for_panel(|press, _| {
            offered.push(press);
            press == Press::Key(Key::Delete)
        });
        assert_eq!(offered, [Press::Key(Key::Space), Press::Key(Key::Delete)]);
        assert!(glance.pressed(Key::Delete) && glance.down(Key::Delete), "the panel still sees the claimed key");
        input.begin_tick();
        assert!(input.key_pressed(Key::Space) && !input.key_pressed(Key::Delete) && !input.key_down(Key::Delete), "the game sees only the key left to it");
        assert_eq!(Key::Delete.label(), "DELETE");
    }

    #[test]
    fn key_from_name_resolves_every_key_case_insensitively() {
        use Key::*;
        let expected: [(&str, Key); 63] = [
            ("a", A), ("b", B), ("c", C), ("d", D), ("e", E), ("f", F), ("g", G), ("h", H),
            ("i", I), ("j", J), ("k", K), ("l", L), ("m", M), ("n", N), ("o", O), ("p", P),
            ("q", Q), ("r", R), ("s", S), ("t", T), ("u", U), ("v", V), ("w", W), ("x", X),
            ("y", Y), ("z", Z),
            ("0", Num0), ("1", Num1), ("2", Num2), ("3", Num3), ("4", Num4),
            ("5", Num5), ("6", Num6), ("7", Num7), ("8", Num8), ("9", Num9),
            ("left", Left), ("right", Right), ("up", Up), ("down", Down),
            ("space", Space), ("enter", Enter), ("escape", Escape), ("tab", Tab),
            ("backspace", Backspace), ("shift", Shift), ("ctrl", Ctrl), ("alt", Alt),
            ("f1", F1), ("f2", F2), ("f3", F3), ("f4", F4), ("f5", F5), ("f6", F6),
            ("f7", F7), ("f8", F8), ("f9", F9), ("f10", F10), ("f11", F11), ("f12", F12),
            ("delete", Delete), ("home", Home), ("end", End),
        ];
        for (i, &(name, key)) in expected.iter().enumerate() {
            assert_eq!(key as usize, i, "expected table covers every Key in order");
            assert_eq!(Key::from_name(name), Some(key), "lowercase '{name}'");
            assert_eq!(Key::from_name(&name.to_ascii_uppercase()), Some(key), "uppercase '{name}'");
            assert_eq!(Key::from_name(key.label()), Some(key), "label '{}'", key.label());
        }
        // Mixed case and escape alias (`ESC` is the label, `escape` is used by scripts).
        assert_eq!(Key::from_name("Esc"), Some(Escape));
        assert_eq!(Key::from_name("Escape"), Some(Escape));
        assert_eq!(Key::from_name("BackSpace"), Some(Backspace));
        assert_eq!(Key::from_name("F12"), Some(F12));

        for bad in ["", " ", "left ", " left", "f0", "f13", "num0", "return", "jmup", "é"] {
            assert_eq!(Key::from_name(bad), None, "unexpected match for '{bad}'");
        }
    }

    #[cfg(feature = "save")]
    #[test]
    fn history_ring_wraparound_round_trips_through_save_and_restores_tracks() {
        let mut src = Input::default();
        src.keep_history(6);
        for tick in 0..10u64 {
            src.set_key(Key::Space, tick % 2 == 0);
            src.set_key(Key::D, tick % 3 == 0);
            src.mouse_window = Vec2::new(tick as f32, 2.0);
            src.mouse_world = Vec2::new(tick as f32 * 4.0, 8.0);
            src.begin_tick();
            src.remember(tick);
        }
        assert_eq!(src.history_range(), 4..10);

        let save = src.to_save_history().expect("history enabled");
        assert_eq!((save.capacity, save.oldest, save.next, save.frames.len()), (6, 4, 10, 6));
        Input::check_save_history(&save).unwrap();

        let mut dst = Input::default();
        dst.load_save_history(Some(&save));
        assert_eq!(dst.history_range(), 4..10);
        assert_eq!(dst.track(4, 10), src.track(4, 10));
        assert_eq!(dst.to_save_history(), Some(save));
    }

    fn bound() -> Input {
        let mut input = Input::default();
        input.bind("jump", [Key::Space]);
        input.bind("jump", [PadButton::South]);
        input.bind_axis("move", Key::A, Key::D);
        input.bind_pad_axis("move", PadAxis::LeftX);
        input
    }

    fn full_frame() -> InputFrame {
        // Bytes from 1 to 127 make every float finite and no field like the one beside it.
        let bytes: [u8; FRAME_BYTES] = std::array::from_fn(|i| (i % 127) as u8 + 1);
        bytemuck::pod_read_unaligned::<InputFrame>(&bytes).known()
    }

    fn log_of(frames: &[InputFrame]) -> InputLog {
        let mut log = InputLog::default();
        for (tick, frame) in frames.iter().enumerate() {
            log.record(tick as u64, 7, *frame);
        }
        log
    }

    fn flags_of(log: &InputLog) -> u32 {
        u32::from_le_bytes(log.to_bytes()[12..16].try_into().unwrap())
    }

    #[test]
    fn a_player_reads_only_its_own_pad() {
        let mut input = bound();
        let read = |input: &Input, n: usize| {
            let p = input.player(n);
            (p.down("jump"), p.pressed("jump"), p.released("jump"), p.value("move"))
        };
        input.set_key(Key::Space, true);
        input.set_player_pad_button(1, PadButton::South, true);
        input.set_player_pad_axis(2, PadAxis::LeftX, -0.5);
        input.begin_tick();
        assert_eq!(read(&input, 1), (true, true, false, 0.0), "its button, and neither the Space key nor player 2's stick");
        assert_eq!(read(&input, 2), (false, false, false, -0.5));
        assert_eq!(read(&input, 3), (false, false, false, 0.0));
        let (one, two) = (input.player(1), input.player(2));
        assert!(one.pad_down(PadButton::South) && one.pad_pressed(PadButton::South) && !two.pad_down(PadButton::South));
        assert_eq!((one.pad_axis(PadAxis::LeftX), two.pad_axis(PadAxis::LeftX)), (0.0, -0.5));
        assert!(two.down("move") && !two.pressed("move"), "a stick is held, but it has no press");

        input.set_player_pad_button(1, PadButton::South, false);
        input.begin_tick();
        assert_eq!(read(&input, 1), (false, false, true, 0.0));
        assert!(input.player(1).pad_released(PadButton::South) && !input.player(2).released("jump"));
        input.set_player_pad_button(3, PadButton::South, true);
        input.set_player_pad_button(3, PadButton::South, false);
        input.begin_tick();
        assert_eq!((read(&input, 3), read(&input, 1)), ((true, true, true, 0.0), (false, false, false, 0.0)));
    }

    #[test]
    fn player_zero_also_reads_the_keyboard_and_mouse() {
        let mut input = bound();
        input.bind("fire", [MouseButton::Left]);
        input.set_key(Key::Space, true);
        input.set_key(Key::D, true);
        input.set_mouse_button(MouseButton::Left, true);
        input.set_player_pad_button(1, PadButton::South, true);
        input.set_player_pad_axis(1, PadAxis::LeftX, -1.0);
        input.begin_tick();
        let zero = input.player(0);
        assert!(zero.down("jump") && zero.pressed("jump") && zero.pressed("fire"));
        assert_eq!((zero.value("move"), input.value("move")), (1.0, 0.0), "the D key and not player 1's stick, which the merged view adds");
        assert!(!zero.pad_down(PadButton::South) && input.pad_down(PadButton::South), "the button is player 1's");
        assert!(!input.player(1).pressed("fire") && input.player(1).value("move") == -1.0);

        input.set_key(Key::D, false);
        input.set_pad_axis(PadAxis::LeftX, 0.25);
        input.set_pad_button(PadButton::South, true);
        input.lose_focus();
        input.begin_tick();
        let zero = input.player(0);
        assert_eq!((zero.value("move"), zero.pad_axis(PadAxis::LeftX)), (0.25, 0.25));
        assert!(zero.pad_pressed(PadButton::South) && zero.released("fire") && zero.down("jump"));
        assert!(!input.player(1).released("fire"));
    }

    #[test]
    fn the_merged_view_is_every_player_as_one() {
        let mut input = bound();
        input.set_player_pad_button(0, PadButton::South, true);
        input.set_player_pad_button(2, PadButton::South, true);
        input.begin_tick();
        assert!(input.pressed("jump") && input.player(0).pressed("jump") && input.player(2).pressed("jump"));
        input.set_player_pad_button(0, PadButton::South, false);
        input.begin_tick();
        assert!(input.down("jump") && !input.pressed("jump") && !input.released("jump") && input.player(0).released("jump"));
        input.set_player_pad_button(3, PadButton::South, true);
        input.begin_tick();
        assert!(input.down("jump") && !input.pressed("jump") && input.player(3).pressed("jump"));
        input.release_player(3);
        input.begin_tick();
        assert!(input.down("jump") && !input.released("jump"), "player 2 still holds it");
        input.set_player_pad_button(2, PadButton::South, false);
        input.begin_tick();
        assert!(!input.down("jump") && input.released("jump") && !input.pressed("jump"));

        input.set_player_pad_axis(1, PadAxis::LeftX, 0.5);
        input.set_player_pad_axis(3, PadAxis::LeftX, -1.0);
        input.begin_tick();
        assert_eq!((input.value("move"), input.player(1).value("move"), input.player(3).value("move")), (-1.0, 0.5, -1.0));
        input.release_player(2);
        input.begin_tick();
        assert_eq!(input.value("move"), -1.0);
        input.release_player(1);
        input.begin_tick();
        assert_eq!((input.value("move"), input.player(1).value("move"), input.player(3).value("move")), (0.0, 0.0, -1.0));

        input.set_player_pad_button(2, PadButton::East, true);
        input.begin_tick();
        let frame = input.frame();
        assert!(frame.pad_down(PadButton::East) && frame.player_down(2, PadButton::East) && !frame.player_down(0, PadButton::East));
        assert_eq!((frame.pad_axis(PadAxis::LeftX), frame.player_axis(3, PadAxis::LeftX)), (0.0, -1.0));
    }

    #[test]
    fn a_first_press_seats_a_player_and_says_it_joined_for_one_tick() {
        const OUT: (bool, bool, bool) = (false, false, false);
        let seats = |input: &Input| {
            [0, 1, 2, 3].map(|n| {
                let p = input.player(n);
                (p.seated(), p.joined(), p.left())
            })
        };
        let mut input = Input::default();
        input.set_player_pad_axis(1, PadAxis::LeftX, 1.0);
        input.set_key(Key::Space, true);
        input.begin_tick();
        assert_eq!(seats(&input), [OUT; 4]);
        input.set_player_pad_button(1, PadButton::South, true);
        assert_eq!(seats(&input), [OUT; 4], "not before the tick begins");
        input.begin_tick();
        assert_eq!(seats(&input), [OUT, (true, true, false), OUT, OUT]);
        assert!(input.frame().seated(1) && !input.frame().seated(0));
        input.set_player_pad_button(1, PadButton::East, true);
        input.begin_tick();
        assert_eq!(seats(&input), [OUT, (true, false, false), OUT, OUT]);
        input.set_pad_button(PadButton::South, true);
        input.begin_tick();
        assert_eq!(seats(&input), [(true, true, false), (true, false, false), OUT, OUT]);
    }

    #[test]
    fn releasing_a_player_says_it_left_for_one_tick() {
        let seat = |input: &Input, n: usize| {
            let p = input.player(n);
            (p.seated(), p.joined(), p.left())
        };
        let mut input = bound();
        input.set_player_pad_button(2, PadButton::South, true);
        input.set_player_pad_axis(2, PadAxis::LeftX, 1.0);
        input.begin_tick();
        input.release_player(2);
        input.release_player(3);
        input.begin_tick();
        assert_eq!((seat(&input, 2), seat(&input, 3)), ((false, false, true), (false, false, false)), "a player with no seat does not leave");
        let two = input.player(2);
        assert!(two.released("jump") && !two.down("jump") && two.value("move") == 0.0, "its pad is let go of");
        input.begin_tick();
        assert_eq!(seat(&input, 2), (false, false, false));

        input.set_player_pad_button(2, PadButton::South, true);
        input.release_player(2);
        input.begin_tick();
        assert_eq!(seat(&input, 2), (false, true, true));
        input.set_player_pad_button(2, PadButton::South, true);
        input.begin_tick();
        input.release_player(2);
        input.set_player_pad_button(2, PadButton::South, true);
        input.begin_tick();
        assert_eq!(seat(&input, 2), (true, true, true));

        input.set_pad_button(PadButton::North, true);
        input.begin_tick();
        input.release_pad();
        input.begin_tick();
        assert_eq!([0, 1, 2, 3].map(|n| seat(&input, n)), [(false, false, true), (false, false, false), (false, false, true), (false, false, false)]);
    }

    #[test]
    fn a_player_out_of_range_reads_nothing() {
        let mut input = bound();
        input.set_key(Key::Space, true);
        input.set_player_pad_button(MAX_PLAYERS, PadButton::South, true);
        input.set_player_pad_axis(usize::MAX, PadAxis::LeftX, 1.0);
        input.release_player(MAX_PLAYERS);
        input.begin_tick();
        assert_eq!(input.device(), InputDevice::Keyboard, "a pad that is no player's is not in use");
        assert!(!input.pad_down(PadButton::South) && input.pad_axis(PadAxis::LeftX) == 0.0);
        let frame = input.frame();
        for n in [MAX_PLAYERS, 5, usize::MAX] {
            let p = input.player(n);
            assert!(!p.down("jump") && !p.pressed("jump") && !p.released("jump") && p.value("move") == 0.0, "player {n}");
            assert!(!p.pad_down(PadButton::South) && p.pad_axis(PadAxis::LeftX) == 0.0 && !p.seated() && !p.joined() && !p.left(), "player {n}");
            assert!(!frame.player_down(n, PadButton::South) && frame.player_axis(n, PadAxis::LeftX) == 0.0 && !frame.seated(n), "player {n}");
        }
    }

    #[test]
    fn a_frame_round_trips_every_player() {
        let frame = full_frame();
        let mut input = Input::default();
        input.set_frame(&frame);
        assert_eq!(bytemuck::bytes_of(&input.frame()), bytemuck::bytes_of(&frame));
        let axes = [0, 1, 2, 3].map(|n| frame.player_axis(n, PadAxis::LeftX));
        assert!((0..MAX_PLAYERS).all(|n| input.player(n).pad_axis(PadAxis::LeftX) == axes[n] && axes.iter().filter(|a| **a == axes[n]).count() == 1), "{axes:?}");

        let mut live = Input::default();
        live.set_player_pad_button(3, PadButton::West, true);
        live.set_mouse_screen(Vec2::new(7.0, 9.0));
        live.begin_tick();
        let before = live.frame();
        assert_eq!(live.with_frame(&frame, |input| input.frame()), frame);
        assert_eq!(live.frame(), before);
        live.read_as(&frame);
        assert_eq!(live.frame(), frame);
        live.read_live();
        assert_eq!(live.frame(), before);

        #[cfg(feature = "save")]
        {
            let json = serde_json::to_string(&frame.to_save()).unwrap();
            assert_eq!(InputFrame::from_save(&serde_json::from_str(&json).unwrap()), frame);
        }
        let log = log_of(&[frame, InputFrame::default(), frame]);
        assert_eq!(InputLog::from_bytes(&log.to_bytes()), Ok(log));
    }

    #[test]
    fn the_screen_mouse_reads_zero_until_set_and_round_trips() {
        let at = Vec2::new(100.0, 50.5);
        let mut input = Input::default();
        input.begin_tick();
        assert_eq!((input.mouse_screen(), input.frame().mouse_screen()), (Vec2::ZERO, Vec2::ZERO));
        input.set_mouse_screen(at);
        assert_eq!(input.mouse_screen(), Vec2::ZERO, "a tick reads where the cursor was when it began");
        input.begin_tick();
        input.set_mouse_screen(Vec2::new(f32::NAN, 1.0));
        input.set_mouse_screen(Vec2::new(1.0, f32::INFINITY));
        input.begin_tick();
        assert_eq!(input.mouse_screen(), at, "a point that is not finite is ignored");
        let frame = input.frame();
        assert_eq!(frame.mouse_screen(), at);

        let mut replayed = Input::default();
        replayed.set_mouse_screen(Vec2::new(3.0, 4.0));
        replayed.set_frame(&frame);
        assert_eq!(replayed.mouse_screen(), at);
        replayed.begin_tick();
        assert_eq!(replayed.mouse_screen(), Vec2::new(3.0, 4.0), "the live cursor is back after the replayed tick");
        assert_eq!(replayed.with_frame(&frame, |input| input.mouse_screen()), at);
        assert_eq!(replayed.mouse_screen(), Vec2::new(3.0, 4.0));
        assert_eq!(InputLog::from_bytes(&log_of(&[frame]).to_bytes()).unwrap().get(0).unwrap().mouse_screen(), at);
    }

    #[test]
    fn a_reinput1_log_is_refused_with_why() {
        let mut old = b"VLINPUT1".to_vec();
        old.extend(88u32.to_le_bytes());
        old.extend(1u32.to_le_bytes());
        for n in [0u64, 77, 1] {
            old.extend(n.to_le_bytes());
        }
        old.extend(1u32.to_le_bytes());
        old.extend([0; 88]);
        let why = "not an input log this engine can play: it was recorded before players were told apart (VLINPUT1); record it again";
        assert_eq!(InputLog::from_bytes(&old), Err(why.to_string()));
        assert_eq!(InputLog::from_bytes(b"VLINPUT1"), Err(why.to_string()), "however little of it there is");
        old[..8].copy_from_slice(b"VLINPUT2");
        assert_eq!(InputLog::from_bytes(&old), Err("not an input log this engine can play: its input frames are 88 bytes and this engine's are 232".to_string()));
    }

    #[test]
    fn a_log_with_unknown_flags_is_refused() {
        let mut bytes = log_of(&[InputFrame::default()]).to_bytes();
        for (flags, shown) in [(0x9u32, "0x9"), (0x8000_0001, "0x80000001"), (0x10, "0x10")] {
            bytes[12..16].copy_from_slice(&flags.to_le_bytes());
            assert_eq!(InputLog::from_bytes(&bytes), Err(format!("not an input log this engine can play: it uses features this engine does not have (flags {shown})")));
        }
        bytes[12..16].copy_from_slice(&0x5u32.to_le_bytes());
        assert!(InputLog::from_bytes(&bytes).is_ok());
    }

    #[test]
    fn a_two_player_log_survives_a_file() {
        let mut input = bound();
        let mut log = InputLog::default();
        for tick in 0..60u64 {
            input.set_player_pad_axis(0, PadAxis::LeftX, if tick < 30 { 1.0 } else { -1.0 });
            input.set_player_pad_axis(1, PadAxis::LeftX, (tick / 20) as f32 * 0.25);
            input.set_player_pad_button(1, PadButton::South, tick % 10 == 3);
            input.begin_tick();
            log.record(tick, 9, input.frame());
        }
        let read = InputLog::from_bytes(&log.to_bytes()).unwrap();
        assert_eq!(read, log);
        let frame = read.get(43).unwrap();
        assert!(frame.player_down(1, PadButton::South) && !frame.player_down(0, PadButton::South) && frame.seated(1) && !frame.seated(0));
        assert_eq!((frame.player_axis(0, PadAxis::LeftX), frame.player_axis(1, PadAxis::LeftX)), (-1.0, 0.5));
        let mut replayed = bound();
        replayed.set_frame(frame);
        assert_eq!((replayed.player(0).value("move"), replayed.player(1).value("move"), replayed.player(1).pressed("jump")), (-1.0, 0.5, true));

        let (mut minus, mut nan) = (InputFrame::default(), InputFrame::default());
        minus.pad_axes[0] = -0.0;
        nan.mouse_world[0] = f32::NAN;
        let odd = log_of(&[InputFrame::default(), minus, minus, nan, nan]);
        let bytes = odd.to_bytes();
        assert_eq!(bytes.len(), 40 + 3 * (4 + 232));
        let read = InputLog::from_bytes(&bytes).unwrap();
        assert!((0..5).all(|t| bytemuck::bytes_of(read.get(t).unwrap()) == bytemuck::bytes_of(odd.get(t).unwrap())));

        let all: InputFrame = bytemuck::pod_read_unaligned(&[0xFF; FRAME_BYTES]);
        let log = log_of(&[all]);
        let kept = log.get(0).unwrap();
        assert!(kept.only_known_bits() && kept.seats == Seats(Seats::KNOWN) && kept.down == [u64::MAX; 2] && kept.players[3].released == u16::MAX);
        let read = InputLog::from_bytes(&log.to_bytes()).unwrap();
        assert_eq!(bytemuck::bytes_of(read.get(0).unwrap()), bytemuck::bytes_of(kept));
    }

    #[test]
    fn a_frame_made_from_bytes_brings_no_unknown_bit_into_a_track_or_the_input() {
        let all: InputFrame = bytemuck::pod_read_unaligned(&[0xFF; FRAME_BYTES]);
        let kept = all.known();
        assert!(!all.only_known_bits() && kept.only_known_bits());

        let track = InputTrack::new(&[all]);
        assert_eq!(bytemuck::bytes_of(&track.frame(0)), bytemuck::bytes_of(&kept));

        let mut input = Input::default();
        input.keep_history(4);
        input.set_frame(&all);
        input.remember(0);
        assert_eq!(bytemuck::bytes_of(&input.frame()), bytemuck::bytes_of(&kept));
        assert_eq!(bytemuck::bytes_of(&input.track(0, 1).frame(0)), bytemuck::bytes_of(&kept));
    }

    #[test]
    fn a_log_does_not_take_the_last_tick_there_is() {
        let held = full_frame();
        let mut log = InputLog::default();
        log.record(u64::MAX, 7, held);
        assert!(log.is_empty());

        log.record(u64::MAX - 1, 7, held);
        log.record_text(u64::MAX - 1, "a");
        log.record(u64::MAX, 7, held);
        log.record_text(u64::MAX, "b");
        assert_eq!((log.start_tick(), log.end_tick(), log.text_at(u64::MAX - 1)), (u64::MAX - 1, u64::MAX, "a"));
        assert_eq!(InputLog::from_bytes(&log.to_bytes()).unwrap(), log);
    }

    #[test]
    fn a_full_log_takes_no_more_ticks_and_says_so() {
        let (still, held) = (InputFrame::default(), full_frame());
        let end = MAX_LOG_TICKS as u64;
        let mut log = InputLog { seed: Some(7), frames: vec![still; MAX_LOG_TICKS], ..InputLog::default() };
        log.record(end, 9, held);
        log.record_text(end, "lost");
        log.record(end + 5, 9, held);
        assert_eq!((log.start_tick(), log.end_tick(), log.seed(), log.get(end - 1), log.text_at(end)), (0, end, Some(7), Some(&still), ""));
        assert_eq!(log.error().as_deref(), Some("the input log is full at 4628197 ticks (21.4 hours at 60 a second) and records no tick from 4628197 on"));

        let bytes = log.to_bytes();
        drop(log);
        assert_eq!(bytes.len(), 40 + 4 + 232, "one run of still frames");
        let mut read = InputLog::from_bytes(&bytes).unwrap();
        assert_eq!((read.start_tick(), read.seed(), read.get(end - 1), read.get(end)), (0, Some(7), Some(&still), None), "a replay plays every tick recorded, then live input");

        read.record(end - 1, 9, held);
        assert_eq!((read.get(end - 1), read.end_tick(), read.error().is_some()), (Some(&held), end, true), "a tick turned back is replaced");
        read.drop_from(end - 10);
        assert_eq!(read.error(), None);
    }

    #[test]
    fn a_log_keeps_at_most_a_mebibyte_of_typed_text() {
        let tick_text = "é".repeat(512);
        let mut log = InputLog::default();
        for tick in 0..1023 {
            log.record(tick, 7, InputFrame::default());
            log.record_text(tick, &tick_text);
        }
        for (tick, typed) in [(1023, "a"), (1024, tick_text.as_str()), (1025, "b"), (1026, "c")] {
            log.record(tick, 7, InputFrame::default());
            log.record_text(tick, typed);
        }
        let lengths = [1022, 1023, 1024, 1025, 1026].map(|t| log.text_at(t).len());
        assert_eq!(lengths, [1024, 1, 1022, 1, 0], "the tick that does not fit is cut after its last whole character");
        assert_eq!((log.text.bytes.len(), log.error().as_deref()), (1 << 20, Some("the input log holds at most 1048576 bytes of typed text, so text typed from tick 1024 on was cut")));

        let read = InputLog::from_bytes(&log.to_bytes()).unwrap();
        assert_eq!(([1024, 1025, 1026].map(|t| read.text_at(t)), read.error()), ([log.text_at(1024), "b", ""], None), "the file keeps what was kept");

        let mut cut = log.clone();
        cut.forget_before(1025);
        assert_eq!(cut.error().as_deref(), Some("the input log holds at most 1048576 bytes of typed text, so text typed from tick 1025 on was cut"));
        log.record(1024, 7, InputFrame::default());
        assert_eq!(log.error(), None, "time turned back to before the cut");
        log.record_text(1024, "é");
        assert_eq!((log.text_at(1024), log.error()), ("é", None));
    }

    #[test]
    fn a_file_with_more_than_a_mebibyte_of_typed_text_is_refused() {
        let tick_text = "a".repeat(1024);
        let mut log = InputLog::default();
        for tick in 0..1025 {
            log.record(tick, 7, InputFrame::default());
            log.record_text(tick, &tick_text);
        }
        assert_eq!(log.text_at(1024), "");
        let mut bytes = log.to_bytes();
        assert!(InputLog::from_bytes(&bytes).is_ok(), "exactly a mebibyte is read");
        let entries = 40 + 4 + 232;
        bytes[entries..entries + 4].copy_from_slice(&1025u32.to_le_bytes());
        bytes.extend(1024u32.to_le_bytes());
        bytes.extend(1024u32.to_le_bytes());
        bytes.extend(tick_text.as_bytes());
        assert_eq!(InputLog::from_bytes(&bytes), Err("not an input log this engine can play: its typed text comes to more than 1048576 bytes, the most this engine takes".to_string()));
    }

    #[test]
    fn a_file_of_long_runs_takes_the_room_of_its_ticks() {
        let (still, held) = (InputFrame::default(), full_frame());
        let mut log = InputLog::default();
        for tick in 0..1000 {
            log.record(tick, 7, still);
        }
        log.record(1000, 7, held);
        let bytes = log.to_bytes();
        assert_eq!(bytes.len(), 40 + 2 * (4 + 232));
        let read = InputLog::from_bytes(&bytes).unwrap();
        assert_eq!((read.frames.capacity(), &read), (1001, &log));
    }

    #[test]
    fn a_log_keeps_typed_text_through_a_file() {
        let mut log = InputLog::default();
        for tick in 10..20u64 {
            log.record(tick, 5, InputFrame::default());
            log.record_text(tick, [(11, "a"), (14, "né"), (19, "!")].iter().find(|(t, _)| *t == tick).map_or("", |(_, typed)| typed));
        }
        assert_eq!([9, 10, 11, 14, 19, 20].map(|t| log.text_at(t)), ["", "", "a", "né", "!", ""]);
        let bytes = log.to_bytes();
        assert_eq!(flags_of(&log), 0x3, "the seed and the text");
        let mut section = 3u32.to_le_bytes().to_vec();
        for (tick, typed) in [(1u32, "a"), (4, "né"), (9, "!")] {
            section.extend(tick.to_le_bytes());
            section.extend((typed.len() as u32).to_le_bytes());
            section.extend(typed.as_bytes());
        }
        assert_eq!(bytes[40 + 4 + 232..], section[..]);
        let read = InputLog::from_bytes(&bytes).unwrap();
        assert_eq!(read, log);
        assert_eq!((read.text_at(14), read.text_at(15)), ("né", ""));

        log.record_text(14, "late");
        log.record_text(20, "early");
        assert_eq!((log.text_at(14), log.text_at(20)), ("né", ""));
        log.record_text(19, "again");
        assert_eq!(log.text_at(19), "again");
        log.record_text(19, "");
        assert_eq!((log.text_at(19), log.text_at(14)), ("", "né"));
        let mut empty = InputLog::default();
        empty.record_text(0, "no tick was recorded");
        assert_eq!((empty.text_at(0), flags_of(&empty)), ("", 0));

        log.record_text(19, &"é".repeat(600));
        assert_eq!(log.text_at(19), "é".repeat(512));
        log.record_text(19, &"€".repeat(400));
        assert_eq!(log.text_at(19), "€".repeat(341));
        assert_eq!(InputLog::from_bytes(&log.to_bytes()), Ok(log));
    }

    #[test]
    fn cutting_a_log_cuts_its_text() {
        let typed = || {
            let mut log = InputLog::default();
            for tick in 0..10u64 {
                log.record(tick, 5, InputFrame::default());
                if [2, 5, 8].contains(&tick) {
                    log.record_text(tick, &format!("t{tick}"));
                }
            }
            log
        };
        let texts = |log: &InputLog| [2, 5, 8].map(|t| log.text_at(t).to_string());
        let survives = |log: &InputLog| assert_eq!(InputLog::from_bytes(&log.to_bytes()).as_ref(), Ok(log));

        let mut log = typed();
        log.drop_from(8);
        assert_eq!(texts(&log), ["t2", "t5", ""]);
        survives(&log);
        log.record(5, 0, InputFrame::default());
        assert_eq!(texts(&log), ["t2", "", ""]);
        log.record_text(5, "new");
        assert_eq!(texts(&log), ["t2", "new", ""]);
        survives(&log);

        let mut log = typed();
        log.drop_before(3);
        assert_eq!(texts(&log), ["", "t5", "t8"]);
        survives(&log);
        log.start_at(8, Some(4));
        assert_eq!((texts(&log), log.seed()), (["", "", "t8"].map(String::from), Some(4)));
        survives(&log);
        log.forget_before(9);
        assert_eq!((log.to_bytes().len(), flags_of(&log)), (40 + 4 + 232, 0), "with its last text cut, the file is the header and the runs");

        let mut log = typed();
        log.record(100, 1, InputFrame::default());
        assert_eq!((texts(&log), flags_of(&log)), (["", "", ""].map(String::from), 1));
        let mut log = typed();
        log.clear();
        assert_eq!(log, InputLog::default());
    }

    #[test]
    fn a_log_with_bad_utf8_text_is_refused() {
        let mut log = log_of(&[InputFrame::default(); 2]);
        log.record_text(1, "ab");
        let mut bytes = log.to_bytes();
        *bytes.last_mut().unwrap() = 0xFF;
        assert_eq!(InputLog::from_bytes(&bytes), Err("not an input log: typed text is not UTF-8".to_string()));
    }

    #[test]
    fn a_damaged_log_says_what_is_wrong_with_it() {
        let (mut held, mut seated) = (InputFrame::default(), InputFrame::default());
        (held.down[0], seated.seats) = (1, Seats(1));
        let mut log = InputLog::default();
        log.record(0, 7, held);
        log.record_text(0, "ab");
        log.record(1, 7, seated);
        log.record_text(1, "c");
        let good = log.to_bytes();
        let (run, text) = (40, 40 + 2 * (4 + 232));
        assert_eq!((good.len(), InputLog::from_bytes(&good)), (text + 4 + 8 + 2 + 8 + 1, Ok(log)));
        let with = |at: usize, new: &[u8]| {
            let mut bytes = good.clone();
            bytes[at..at + new.len()].copy_from_slice(new);
            InputLog::from_bytes(&bytes).unwrap_err()
        };
        let cut = |len: usize| InputLog::from_bytes(&good[..len]).unwrap_err();
        let no = |why: &str| format!("not an input log: {why}");
        let unplayable = |why: &str| format!("not an input log this engine can play: {why}");

        assert_eq!(InputLog::from_bytes(b"something else entirely, and long enough").unwrap_err(), no("the file does not start with VLINPUT2"));
        assert_eq!(cut(20), no("it ends in the middle of its header"));
        assert_eq!(with(12, &2u32.to_le_bytes()), no("its header holds a seed it says it does not have"));
        assert_eq!(with(32, &(MAX_LOG_TICKS as u64 + 1).to_le_bytes()), no("it claims more ticks than a log can hold"));
        assert_eq!(with(16, &u64::MAX.to_le_bytes()), no("it claims more ticks than a log can hold"));
        assert_eq!(cut(run + 100), no("it ends in the middle of a frame"));
        assert_eq!(cut(run + 4 + 232 + 3), no("it ends in the middle of a frame"));
        assert_eq!(with(run, &0u32.to_le_bytes()), no("a run of frames has an impossible length"));
        assert_eq!(with(run, &3u32.to_le_bytes()), no("a run of frames has an impossible length"));
        for at in [100, 96 + 3, 104 + 32 + 6] {
            assert_eq!(with(run + 4 + at, &[0x80]), unplayable("a frame holds input this engine does not have"), "frame byte {at}");
        }
        assert_eq!(cut(text), no("it ends in the middle of its typed text"));
        assert_eq!(cut(text + 4 + 3), no("it ends in the middle of its typed text"));
        assert_eq!(cut(good.len() - 1), no("it ends in the middle of its typed text"));
        assert_eq!(with(text, &0u32.to_le_bytes()), no("it claims typed text it does not hold"));
        assert_eq!(with(text + 4, &2u32.to_le_bytes()), no("typed text is out of tick order"));
        assert_eq!(with(text + 4 + 8 + 2, &0u32.to_le_bytes()), no("typed text is out of tick order"));
        let mut late = good.clone();
        late[16..24].copy_from_slice(&(u64::MAX - 2).to_le_bytes());
        assert_eq!(InputLog::from_bytes(&late).map(|log| (log.end_tick(), log.text_at(u64::MAX - 1).to_string())), Ok((u64::MAX, "c".to_string())));
        late[text + 4..text + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(InputLog::from_bytes(&late).unwrap_err(), no("typed text is out of tick order"));
        assert_eq!(with(text + 8, &0u32.to_le_bytes()), no("a tick of typed text is empty"));
        assert_eq!(with(text + 8, &1025u32.to_le_bytes()), unplayable("a tick holds 1025 bytes of typed text and this engine takes at most 1024"));
        assert_eq!(with(text, &1u32.to_le_bytes()), no("it has bytes after its end"));
        let mut long = good.clone();
        long.push(0);
        assert_eq!(InputLog::from_bytes(&long).unwrap_err(), no("it has bytes after its end"));
    }

    #[test]
    fn a_log_round_trips_the_hitstop_bit() {
        let mut log = log_of(&[InputFrame::default(); 4]);
        assert!(log.hitstop_enabled() && InputLog::from_bytes(&log.to_bytes()).unwrap().hitstop_enabled());
        log.set_hitstop_enabled(false);
        assert_eq!(flags_of(&log), 0x5, "the seed, and hit-stop off");
        let read = InputLog::from_bytes(&log.to_bytes()).unwrap();
        assert!(!read.hitstop_enabled() && read == log);
        log.record(4, 0, InputFrame::default());
        log.drop_from(4);
        log.drop_before(1);
        log.start_at(2, Some(3));
        log.record(100, 0, InputFrame::default());
        assert!(!log.hitstop_enabled() && !log.clone().hitstop_enabled());
        log.clear();
        assert!(log.hitstop_enabled());
        log.set_hitstop_enabled(false);
        log.set_hitstop_enabled(true);
        assert_eq!(log, InputLog::default());
    }

    #[test]
    fn a_log_with_no_text_and_hitstop_on_sets_only_the_seed_flag() {
        let mut log = log_of(&[InputFrame::default(); 3]);
        assert_eq!((flags_of(&log), log.to_bytes().len()), (0x1, 40 + 4 + 232), "the header and one run");
        log.drop_before(1);
        assert_eq!(flags_of(&log), 0x0, "cut at its start, it has no seed either");
    }

    #[cfg(feature = "save")]
    #[test]
    fn a_frame_save_round_trips_the_screen_mouse_and_reads_zero_from_format_6() {
        let frame = full_frame();
        let save = frame.to_save();
        assert_eq!((save.mouse_screen, save.seats, save.players[3].axes), (frame.mouse_screen, frame.seats.0, frame.players[3].axes));
        let read: InputFrameSave = serde_json::from_str(&serde_json::to_string(&save).unwrap()).unwrap();
        assert_eq!((InputFrame::from_save(&read), &read), (frame, &save));

        let mut input = Input::default();
        input.set_key(Key::J, true);
        input.mouse_world = Vec2::new(12.0, 34.0);
        input.begin_tick();
        let old = input.frame();
        let json = serde_json::to_value(old.to_save()).unwrap();
        let mut keys: Vec<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["down", "mouse_window", "mouse_world", "pad_axes", "pressed", "released"]);
        let read = InputFrame::from_save(&serde_json::from_value(json).unwrap());
        assert_eq!((read, read.mouse_screen(), read.seats, read.players), (old, Vec2::ZERO, Seats(0), [PadState::NONE; MAX_PLAYERS]));

        let mut odd = old.to_save();
        odd.seats = u32::MAX;
        assert_eq!(InputFrame::from_save(&odd).seats, Seats(Seats::KNOWN));
    }

    #[test]
    fn pad_family_classifies_vendor_ids_and_device_names() {
        // First-party vendor IDs win even with generic or empty OS names.
        assert_eq!(PadFamily::classify(Some(0x054C), "Wireless Controller"), PadFamily::PlayStation);
        assert_eq!(PadFamily::classify(Some(0x054C), ""), PadFamily::PlayStation);
        assert_eq!(PadFamily::classify(Some(0x057E), "Pro Controller"), PadFamily::Nintendo);
        assert_eq!(PadFamily::classify(Some(0x057E), ""), PadFamily::Nintendo);
        assert_eq!(PadFamily::classify(Some(0x045E), "Controller"), PadFamily::Xbox);
        assert_eq!(PadFamily::classify(Some(0x045E), ""), PadFamily::Xbox);
        assert_eq!(PadFamily::classify(Some(0x28DE), "Steam Virtual Gamepad"), PadFamily::Xbox);

        // Multi-platform third-party vendors (e.g. 8BitDo 0x2DC8) follow model/name cues.
        assert_eq!(PadFamily::classify(Some(0x2DC8), "8BitDo SN30 Pro"), PadFamily::Nintendo);
        assert_eq!(PadFamily::classify(Some(0x2DC8), "8BitDo Pro 2"), PadFamily::Nintendo);
        assert_eq!(PadFamily::classify(Some(0x2DC8), "8BitDo Ultimate Wired Controller for Xbox"), PadFamily::Xbox);

        // Name-only classification (no vendor ID).
        for ps in ["DualSense Wireless Controller", "DualShock 4", "Sony PlayStation 5 Controller", "PS4 Controller", "SIXAXIS"] {
            assert_eq!(PadFamily::classify(None, ps), PadFamily::PlayStation, "expected PlayStation for {ps:?}");
        }
        for nin in ["Nintendo Switch Pro Controller", "Joy-Con (L)", "Pro Controller", "SNES USB Gamepad", "Wii U Pro Controller"] {
            assert_eq!(PadFamily::classify(None, nin), PadFamily::Nintendo, "expected Nintendo for {nin:?}");
        }
        for xb in ["Xbox Wireless Controller", "XInput Standard Gamepad", "Xbox Elite Pro Controller", "Steam Deck"] {
            assert_eq!(PadFamily::classify(None, xb), PadFamily::Xbox, "expected Xbox for {xb:?}");
        }
        for generic in ["", "Generic USB Joystick", "USB Gamepad", "Controller"] {
            assert_eq!(PadFamily::classify(None, generic), PadFamily::Generic, "expected Generic for {generic:?}");
            assert_eq!(PadFamily::classify(Some(0x1234), generic), PadFamily::Generic, "expected Generic for unknown VID + {generic:?}");
        }
    }

    #[test]
    fn pad_button_and_axis_labels_match_all_four_families() {
        let all_buttons = [
            PadButton::South, PadButton::East, PadButton::North, PadButton::West,
            PadButton::L1, PadButton::R1, PadButton::L2, PadButton::R2,
            PadButton::Select, PadButton::Start, PadButton::LeftStick, PadButton::RightStick,
            PadButton::DPadUp, PadButton::DPadDown, PadButton::DPadLeft, PadButton::DPadRight,
        ];
        let expected: [(PadFamily, [&str; 16], [&str; 6]); 4] = [
            (
                PadFamily::Xbox,
                ["A", "B", "Y", "X", "LB", "RB", "LT", "RT", "VIEW", "MENU", "LS CLICK", "RS CLICK", "DPAD UP", "DPAD DOWN", "DPAD LEFT", "DPAD RIGHT"],
                ["LS", "LS", "RS", "RS", "LT", "RT"],
            ),
            (
                PadFamily::PlayStation,
                ["CROSS", "CIRCLE", "TRIANGLE", "SQUARE", "L1", "R1", "L2", "R2", "SHARE", "OPTIONS", "L3", "R3", "DPAD UP", "DPAD DOWN", "DPAD LEFT", "DPAD RIGHT"],
                ["LS", "LS", "RS", "RS", "L2", "R2"],
            ),
            (
                PadFamily::Nintendo,
                ["B", "A", "X", "Y", "L", "R", "ZL", "ZR", "MINUS", "PLUS", "LS CLICK", "RS CLICK", "DPAD UP", "DPAD DOWN", "DPAD LEFT", "DPAD RIGHT"],
                ["LS", "LS", "RS", "RS", "ZL", "ZR"],
            ),
            (
                PadFamily::Generic,
                ["SOUTH", "EAST", "NORTH", "WEST", "L1", "R1", "L2", "R2", "SELECT", "START", "L3", "R3", "DPAD UP", "DPAD DOWN", "DPAD LEFT", "DPAD RIGHT"],
                ["LS", "LS", "RS", "RS", "L2", "R2"],
            ),
        ];
        let all_axes = [
            PadAxis::LeftX, PadAxis::LeftY, PadAxis::RightX, PadAxis::RightY,
            PadAxis::LeftTrigger, PadAxis::RightTrigger,
        ];
        let drawable = |s: &str| !s.is_empty() && s.chars().all(|c| (' '..='_').contains(&c));

        for (family, btn_labels, axis_labels) in expected {
            for (btn, want) in all_buttons.into_iter().zip(btn_labels) {
                assert_eq!(btn.label_for(family), want, "{family:?} {btn:?}");
                assert_eq!(Button::from(btn).label_for(family), want, "Button::label_for {family:?} {btn:?}");
                assert!(drawable(want), "{want:?} must be drawable by built-in font");
            }
            for (axis, want) in all_axes.into_iter().zip(axis_labels) {
                assert_eq!(axis.label_for(family), want, "{family:?} {axis:?}");
                assert!(drawable(want), "{want:?} must be drawable by built-in font");
            }
        }
        assert_eq!(Button::from(Key::Space).label_for(PadFamily::PlayStation), "SPACE");
        assert_eq!(Button::from(MouseButton::Left).label_for(PadFamily::Nintendo), "LMB");
    }

    #[test]
    fn input_pad_family_and_hints_follow_active_family_per_player() {
        let mut input = Input::default();
        input.bind("jump", [Key::Space]);
        input.bind("jump", [PadButton::South]);
        input.bind("cancel", [PadButton::East]);
        input.bind("attack", [PadButton::West]);
        input.bind("special", [PadButton::North]);
        input.bind_pad_axis("aim_l", PadAxis::LeftTrigger);

        assert_eq!(input.pad_family(0), PadFamily::Xbox);
        assert_eq!(input.pad_family(MAX_PLAYERS), PadFamily::Generic);

        input.set_pad_family(0, PadFamily::PlayStation);
        input.set_pad_family(1, PadFamily::Nintendo);
        input.set_pad_family(2, PadFamily::Generic);
        input.set_pad_family(MAX_PLAYERS, PadFamily::PlayStation); // out of range ignored
        assert_eq!(input.pad_family(0), PadFamily::PlayStation);
        assert_eq!(input.pad_family(1), PadFamily::Nintendo);
        assert_eq!(input.pad_family(2), PadFamily::Generic);
        assert_eq!(input.pad_family(MAX_PLAYERS), PadFamily::Generic);

        // Device switches to Gamepad when player 0 presses a pad button.
        input.set_pad_button(PadButton::South, true);
        assert_eq!(input.hint("{jump}/{cancel}/{attack}/{special} {aim_l}"), "CROSS/CIRCLE/SQUARE/TRIANGLE L2");
        assert_eq!(input.player(0).pad_family(), PadFamily::PlayStation);
        assert_eq!(input.player(1).pad_family(), PadFamily::Nintendo);
        assert_eq!(input.player(1).hint("{jump}/{cancel}/{attack}/{special} {aim_l}"), "B/A/Y/X ZL");
        assert_eq!(input.player(2).hint("{jump}/{cancel}/{attack}/{special} {aim_l}"), "SOUTH/EAST/WEST/NORTH L2");

        // Replaying a recorded frame does not overwrite live pad_family.
        input.set_frame(&InputFrame::default());
        assert_eq!(input.pad_family(0), PadFamily::PlayStation);
        assert_eq!(input.pad_family(1), PadFamily::Nintendo);
    }

    #[test]
    fn button_icon_tags_parse_canonical_aliases_and_emit_rich_text_hints() {
        use crate::assets::{SpriteSheet, Tag};
        use crate::types::{Sprite, StackStr};

        assert_eq!(parse_button_icon_tag("xbox_south"), Some(ButtonIconTag::Slot(ButtonIconSlot::Pad(PadFamily::Xbox, PadIcon::South))));
        assert_eq!(parse_button_icon_tag("xbox/a"), Some(ButtonIconTag::Slot(ButtonIconSlot::Pad(PadFamily::Xbox, PadIcon::South))));
        assert_eq!(parse_button_icon_tag("ps_cross"), Some(ButtonIconTag::Slot(ButtonIconSlot::Pad(PadFamily::PlayStation, PadIcon::South))));
        assert_eq!(parse_button_icon_tag("playstation_square"), Some(ButtonIconTag::Slot(ButtonIconSlot::Pad(PadFamily::PlayStation, PadIcon::West))));
        assert_eq!(parse_button_icon_tag("switch_zl"), Some(ButtonIconTag::Slot(ButtonIconSlot::Pad(PadFamily::Nintendo, PadIcon::L2))));
        assert_eq!(parse_button_icon_tag("nintendo_b"), Some(ButtonIconTag::Slot(ButtonIconSlot::Pad(PadFamily::Nintendo, PadIcon::South))));
        assert_eq!(parse_button_icon_tag("generic_start"), Some(ButtonIconTag::Slot(ButtonIconSlot::Pad(PadFamily::Generic, PadIcon::Start))));
        assert_eq!(parse_button_icon_tag("dpad"), Some(ButtonIconTag::SharedPad(PadIcon::DPad)));
        assert_eq!(parse_button_icon_tag("key_space"), Some(ButtonIconTag::Slot(ButtonIconSlot::Key(Key::Space))));
        assert_eq!(parse_button_icon_tag("key_home"), Some(ButtonIconTag::Slot(ButtonIconSlot::Key(Key::Home))));
        assert_eq!(parse_button_icon_tag("key_end"), Some(ButtonIconTag::Slot(ButtonIconSlot::Key(Key::End))));
        assert_eq!(parse_button_icon_tag("lmb"), Some(ButtonIconTag::Slot(ButtonIconSlot::Mouse(MouseButton::Left))));
        assert_eq!(parse_button_icon_tag("coin"), None);
        assert_eq!(parse_button_icon_tag(""), None);

        let tag = |name: &str, frame: usize| Tag { name: name.into(), from: frame, to: frame, ..Default::default() };
        let sheet = SpriteSheet {
            frames: vec![Sprite::WHITE; 9],
            tags: vec![
                tag("xbox_a", 0),
                tag("xbox_x", 1),
                tag("xbox_ls", 2),
                tag("ps_cross", 3),
                tag("ps_square", 4),
                tag("ps_ls", 5),
                tag("dpad", 6),
                tag("key_space", 7),
                tag("ignored_decor", 8),
            ],
            ..Default::default()
        };
        let icons = ButtonIconSet::from_sheet(&sheet);
        assert!(icons.contains(ButtonIconSlot::Pad(PadFamily::Xbox, PadIcon::South)));
        assert!(icons.contains(ButtonIconSlot::Pad(PadFamily::PlayStation, PadIcon::South)));
        assert!(!icons.contains(ButtonIconSlot::Pad(PadFamily::Nintendo, PadIcon::South)));
        assert!(icons.contains(ButtonIconSlot::Pad(PadFamily::Nintendo, PadIcon::DPad)));
        assert!(icons.contains(ButtonIconSlot::Key(Key::Space)));

        let mut input = Input::default();
        input.bind("jump", [Key::Space]);
        input.bind("jump", [PadButton::South]);
        input.bind("dig", [Key::J]);
        input.bind("dig", [PadButton::West]);
        input.bind_axis("move", Key::A, Key::D);
        input.bind_pad_axis("move", PadAxis::LeftX);
        input.bind_axis("climb", PadButton::DPadUp, PadButton::DPadDown);
        input.bind_axis("page", PadButton::L1, PadButton::R1);
        input.set_button_icons(icons);

        let line = "{color:#ffcc00}{move}{/} MOVE  {jump} JUMP  {dig} DIG  {climb} CLIMB  {page} PAGE  {{ok}}";

        // Keyboard: key_space has an icon; A/D and J fall back to text; climb/page fall back to pad.
        assert_eq!(
            input.hint(line),
            "{color:#ffcc00}A/D{/} MOVE  {icon:key_space} JUMP  J DIG  {icon:xbox_dpad} CLIMB  LB/RB PAGE  {{ok}}"
        );

        // Xbox pad: icons for LS, South, West, shared DPad; textual fallback for L1/R1.
        input.set_pad_family(0, PadFamily::Xbox);
        input.set_pad_button(PadButton::South, true);
        assert_eq!(
            input.hint(line),
            "{color:#ffcc00}{icon:xbox_ls}{/} MOVE  {icon:xbox_south} JUMP  {icon:xbox_west} DIG  {icon:xbox_dpad} CLIMB  LB/RB PAGE  {{ok}}"
        );

        // PlayStation pad: switches inline icon names to PlayStation family.
        input.set_pad_family(0, PadFamily::PlayStation);
        let mut buf = StackStr::<256>::new();
        let formatted = input.hint_into(line, &mut buf);
        assert_eq!(
            formatted,
            "{color:#ffcc00}{icon:playstation_ls}{/} MOVE  {icon:playstation_south} JUMP  {icon:playstation_west} DIG  {icon:playstation_dpad} CLIMB  L1/R1 PAGE  {{ok}}"
        );

        // Nintendo pad: no face/stick icons registered -> falls back cleanly to Nintendo labels,
        // while still using the shared DPad icon.
        input.set_pad_family(1, PadFamily::Nintendo);
        let mut p1_buf = StackStr::<256>::new();
        assert_eq!(
            input.player(1).hint_into(line, &mut p1_buf),
            "{color:#ffcc00}LS{/} MOVE  B JUMP  Y DIG  {icon:nintendo_dpad} CLIMB  L/R PAGE  {{ok}}"
        );

        // Clearing button icons reverts every hint to plain family-accurate text.
        input.clear_button_icons();
        assert_eq!(
            input.hint("{jump} JUMP  {dig} DIG"),
            "CROSS JUMP  SQUARE DIG"
        );
    }

    #[test]
    fn rumble_merges_overlapping_requests_per_motor_and_counts_down_per_tick() {
        let mut input = Input::default();
        assert_eq!(input.rumble_state(0), Rumble::ZERO);

        // Two overlapping rumbles with different motor peaks and durations:
        // A: strong=0.8, weak=0.2 for 2 ticks
        // B: strong=0.3, weak=0.9 for 4 ticks
        input.rumble(0, 0.8, 0.2, 2);
        input.rumble(0, 0.3, 0.9, 4);
        assert_eq!(input.rumble_state(0), Rumble { strong: 0.8, weak: 0.9 }, "strongest intensity per motor wins immediately");

        // Tick 1: both still active (A: 1 left, B: 3 left).
        input.begin_tick();
        assert_eq!(input.rumble_state(0), Rumble { strong: 0.8, weak: 0.9 });

        // Tick 2: A expires, B continues with its own motor levels (B: 2 left).
        input.begin_tick();
        assert_eq!(input.rumble_state(0), Rumble { strong: 0.3, weak: 0.9 }, "once A expires, B's own strong motor level remains");

        // Tick 3: B still active (1 left).
        input.begin_tick();
        assert_eq!(input.rumble_state(0), Rumble { strong: 0.3, weak: 0.9 });

        // Tick 4: B expires.
        input.begin_tick();
        assert_eq!(input.rumble_state(0), Rumble::ZERO);
    }

    #[test]
    fn rumble_clamps_values_isolates_players_and_ignores_invalid_requests() {
        let mut input = Input::default();
        input.rumble(0, 2.5, -0.5, 2);
        input.rumble(1, f32::NAN, 0.4, 2);
        input.rumble(2, 0.6, 0.7, 0);
        input.rumble(3, 0.0, 0.0, 5);
        input.rumble(MAX_PLAYERS, 1.0, 1.0, 5);

        assert_eq!(input.rumble_state(0), Rumble { strong: 1.0, weak: 0.0 });
        assert_eq!(input.rumble_state(1), Rumble { strong: 0.0, weak: 0.4 });
        assert_eq!(input.rumble_state(2), Rumble::ZERO, "zero ticks is ignored");
        assert_eq!(input.rumble_state(3), Rumble::ZERO, "zero intensity is ignored");
        assert_eq!(input.rumble_state(MAX_PLAYERS), Rumble::ZERO, "out-of-range player reads zero");

        input.stop_player_rumble(0);
        assert_eq!(input.rumble_state(0), Rumble::ZERO);
        assert_eq!(input.rumble_state(1), Rumble { strong: 0.0, weak: 0.4 }, "stopping one player leaves others running");

        input.release_player(1);
        assert_eq!(input.rumble_state(1), Rumble::ZERO, "releasing a player stops its rumble");
    }

    #[test]
    fn rumble_stops_on_focus_loss_and_is_suppressed_during_replay() {
        let mut input = Input::default();
        input.rumble(0, 0.9, 0.6, 10);
        input.rumble(2, 0.5, 0.5, 10);

        // Focus loss clears active rumble immediately and suppresses rumble on the focus-lost tick.
        input.lose_focus();
        assert_eq!((input.rumble_state(0), input.rumble_state(2)), (Rumble::ZERO, Rumble::ZERO));
        input.rumble(0, 1.0, 1.0, 5);
        assert_eq!(input.rumble_state(0), Rumble::ZERO, "suppressed while focus loss is pending");
        input.begin_tick();
        assert!(input.focus_lost());
        input.rumble(0, 1.0, 1.0, 5);
        assert_eq!(input.rumble_state(0), Rumble::ZERO, "suppressed on the focus_lost tick");

        // Next live tick resumes normal rumble.
        input.begin_tick();
        assert!(!input.focus_lost());
        input.rumble(0, 0.7, 0.3, 5);
        assert_eq!(input.rumble_state(0), Rumble { strong: 0.7, weak: 0.3 });

        // Replaying a recorded frame clears active rumble and suppresses new rumble calls.
        let frame = input.frame();
        input.set_frame(&frame);
        assert_eq!(input.rumble_state(0), Rumble::ZERO, "entering replay clears active rumble");
        input.rumble(0, 1.0, 1.0, 5);
        assert_eq!(input.rumble_state(0), Rumble::ZERO, "replay emits zero rumble");

        // Returning to a live tick allows rumble again.
        input.begin_tick();
        input.rumble(0, 0.4, 0.8, 2);
        assert_eq!(input.rumble_state(0), Rumble { strong: 0.4, weak: 0.8 });
        input.stop_rumble();
        assert_eq!(input.rumble_state(0), Rumble::ZERO);
    }

    #[test]
    fn rumble_does_not_change_input_frame_or_log_and_never_allocates() {
        let mut plain = Input::default();
        let mut rumbled = Input::default();
        for tick in 0..8u64 {
            plain.set_player_pad_button(0, PadButton::South, tick % 2 == 0);
            rumbled.set_player_pad_button(0, PadButton::South, tick % 2 == 0);
            plain.begin_tick();
            rumbled.begin_tick();
            rumbled.rumble(0, 0.9, 0.5, 4);
            rumbled.rumble(1, 0.3, 0.8, 3);
            assert_eq!(plain.frame(), rumbled.frame(), "InputFrame must not include rumble at tick {tick}");
        }

        let before = crate::test_alloc::alloc_count();
        for i in 0..64u32 {
            rumbled.rumble((i as usize) % MAX_PLAYERS, 0.5, 0.75, (i % 10) + 1);
            let _ = rumbled.rumble_state((i as usize) % MAX_PLAYERS);
            rumbled.begin_tick();
        }
        rumbled.stop_rumble();
        let after = crate::test_alloc::alloc_count();
        assert_eq!(after - before, 0, "rumble queue must never heap-allocate");
    }

    #[test]
    fn rumble_queue_keeps_strongest_entries_when_more_than_slot_limit_overlap() {
        let mut q = RumbleQueue::NONE;
        for i in 1..=(MAX_RUMBLE_SLOTS as u32 + 4) {
            q.push(0, (i as f32) * 0.04, 0.1, i);
        }
        // The strongest pushed entry had strong = (MAX_RUMBLE_SLOTS + 4) * 0.04 = 0.80.
        assert!((q.levels(0).strong - 0.8).abs() < 1e-6);
        assert_eq!(q.levels(0).weak, 0.1);
        for _ in 0..(MAX_RUMBLE_SLOTS as u32 + 4) {
            q.tick();
        }
        assert_eq!(q.levels(0), Rumble::ZERO);
    }

    #[test]
    fn typed_text_latches_per_tick_strips_controls_and_caps_at_max_tick_text() {
        let mut input = Input::default();
        assert_eq!(input.text(), "");
        input.type_text("Ünï ");
        input.type_text("名\n\r\t\x08前");
        assert_eq!(input.text(), "", "typed text waits until the tick begins");

        input.begin_tick();
        assert_eq!(input.text(), "Ünï 名前");
        assert_eq!(input.device(), InputDevice::Keyboard);

        input.begin_tick();
        assert_eq!(input.text(), "", "latched text lasts for one tick only");

        // Cap at MAX_TICK_TEXT without splitting multi-byte UTF-8 characters.
        let overflow = "名".repeat(400); // 1200 bytes > 1024 -> 341 chars = 1023 bytes
        input.type_text(&overflow);
        input.begin_tick();
        assert_eq!(input.text().len(), 341 * 3);
        assert_eq!(input.text().chars().count(), 341);

        // set_frame_with_text replays text and drops stray live typed text; set_frame clears text.
        input.type_text("stray");
        input.set_frame_with_text(&InputFrame::default(), "Ünï 名前");
        assert_eq!(input.text(), "Ünï 名前");
        input.begin_tick();
        assert_eq!(input.text(), "", "stray text typed during replay was dropped");

        // with_frame hides live typed text from echoes and restores it afterward.
        input.type_text("live");
        input.begin_tick();
        assert_eq!(input.with_frame(&InputFrame::default(), |inp| inp.text().to_string()), "");
        assert_eq!(input.text(), "live");

        input.set_frame(&InputFrame::default());
        assert_eq!(input.text(), "");
    }

    #[test]
    fn ime_composing_is_live_validates_cursor_and_clears_on_focus_loss() {
        let mut input = Input::default();
        assert_eq!(input.composing(), None);

        input.set_composing("なまえ", Some((3, 9)));
        assert_eq!(input.composing(), Some(("なまえ", Some((3, 9)))));

        // Mid-character or reversed or out-of-range byte offsets clamp to valid UTF-8 boundaries.
        input.set_composing("名前", Some((99, 1)));
        let (text, cursor) = input.composing().unwrap();
        assert_eq!(text, "名前");
        assert_eq!(cursor, Some((0, 6)));

        // Live state: survives begin_tick without changing.
        input.begin_tick();
        assert_eq!(input.composing(), Some(("名前", Some((0, 6)))));

        // Empty preedit clears composing.
        input.set_composing("", Some((0, 0)));
        assert_eq!(input.composing(), None);

        // Focus loss clears active composing state.
        input.set_composing("かな", Some((0, 6)));
        input.lose_focus();
        assert_eq!(input.composing(), None);
    }

    #[test]
    fn home_and_end_keys_work_like_every_other_key() {
        let mut input = Input::default();
        input.set_key(Key::Home, true);
        input.set_key(Key::End, true);
        input.begin_tick();
        assert!(input.key_pressed(Key::Home) && input.key_down(Key::Home));
        assert!(input.key_pressed(Key::End) && input.key_down(Key::End));
        assert_eq!((Key::Home.label(), Key::End.label()), ("HOME", "END"));
        assert_eq!((Key::from_name("home"), Key::from_name("END")), (Some(Key::Home), Some(Key::End)));
    }

    #[test]
    fn idle_input_ticks_do_not_allocate() {
        let mut input = Input::default();
        // Warm up
        for _ in 0..8 {
            input.begin_tick();
            assert_eq!(input.text(), "");
            assert_eq!(input.composing(), None);
        }
        let before = crate::test_alloc::alloc_count();
        for _ in 0..200 {
            input.type_text("");
            input.type_text("\r\n");
            input.begin_tick();
            assert_eq!(input.text(), "");
            input.set_frame_with_text(&InputFrame::default(), "");
        }
        let after = crate::test_alloc::alloc_count();
        assert_eq!(after - before, 0, "idle input ticks allocated {} times", after - before);
    }
}
