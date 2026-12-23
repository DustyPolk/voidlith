//! Pure-CPU immediate-mode **Menu Kit** layout, focus navigation, and control state machine
//! (ADR-0016, SPEC.md section 8.9).
//!
//! All coordinates are integer pixels (Rule R3) and all per-frame state lives in fixed-capacity
//! `Copy` buffers with zero steady-state heap allocations (Rule R4).

use crate::assets::Rect;
use crate::color::Color;
use crate::input::{
    Button, Input, Key, MouseButton, PadAxis, PadButton, RebindConflict, TextField,
};
pub use crate::input::{UI_ACCEPT, UI_BACK, UI_DOWN, UI_LEFT, UI_RIGHT, UI_UP};
use crate::sim::StateHash;
use crate::types::{FontId, Panel, StackStr};
use glam::Vec2;
use std::fmt::Write as _;

/// Maximum focusable controls tracked by one [`MenuState`] without heap allocation.
pub const MAX_MENU_ITEMS: usize = 64;

/// Threshold at which a gamepad left stick counts as pushed for menu navigation.
const STICK_ON: f32 = 0.55;
/// Release threshold for gamepad left-stick hysteresis.
const STICK_OFF: f32 = 0.30;

/// Width in pixels of the scrollable list's right-hand scrollbar/arrow strip.
const LIST_SCROLLBAR_W: i32 = 10;

/// Stack direction for a **Menu Kit** container.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum MenuDirection {
    /// Controls stack top-to-bottom (`ui_up`/`ui_down` navigate; `ui_left`/`ui_right` adjust).
    #[default]
    Column,
    /// Controls lay out left-to-right (`ui_left`/`ui_right` navigate; `ui_up`/`ui_down` adjust).
    Row,
}

/// Single-struct appearance and layout skin for the immediate-mode **Menu Kit** (ADR-0016).
///
/// Defaults to a crisp, readable pixel-art dark slate skin with gold focus accents. Override
/// any subset with fluent builders (`.panel(...)`, `.font(...)`, `.padding(...)`, `.spacing(...)`,
/// `.row_height(...)`, colors, etc.). `Copy`, zero heap allocations.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct UiStyle {
    /// Optional 9-slice panel for the menu container background (`None` = built-in pixel box).
    pub panel: Option<Panel>,
    /// Optional 9-slice panel for individual control backgrounds (`None` = built-in pixel row).
    pub item_panel: Option<Panel>,
    /// Bitmap font used for all labels and readouts (`FontId::BUILTIN` by default).
    pub font: FontId,
    /// Inner container padding on all four sides in whole pixels (default `4`).
    pub padding: u32,
    /// Gap between consecutive controls in whole pixels (default `2`).
    pub spacing: u32,
    /// Height of one standard control row in whole pixels (default `12`).
    pub row_height: u32,
    /// Width of one item in a top-level [`MenuDirection::Row`] menu in whole pixels (default `56`).
    pub item_width: u32,
    /// Border thickness for the built-in default pixel skin in whole pixels (default `1`).
    pub border: u32,
    /// Slider track width in whole pixels (default `48`).
    pub slider_width: u32,
    /// Slider track height in whole pixels (default `5`).
    pub slider_height: u32,
    /// Container fill colour when `panel` is `None`.
    pub bg: Color,
    /// Container border colour when `panel` is `None`.
    pub border_color: Color,
    /// Unfocused control row fill colour.
    pub item_bg: Color,
    /// Focused control row fill colour.
    pub item_focus_bg: Color,
    /// Active / editing / key-capturing control fill colour.
    pub item_active_bg: Color,
    /// Normal label and value text colour.
    pub text: Color,
    /// Focused label and value text colour.
    pub text_focus: Color,
    /// Muted / secondary / off-state text colour.
    pub text_muted: Color,
    /// Accent colour for focus bars, slider fill, toggle-on pips, and text caret.
    pub accent: Color,
    /// Warning / conflict highlight colour for key-capture conflicts.
    pub danger: Color,
    /// Tint applied to `panel` when set (default `Color::WHITE`).
    pub panel_tint: Color,
    /// Optional 1 px **Rich Text** outline colour applied to menu labels.
    pub outline: Option<Color>,
    /// When `true` (default), clips menu contents to container bounds via hardware **UI Clip**.
    pub clip: bool,
}

impl Default for UiStyle {
    fn default() -> Self {
        Self::new()
    }
}

impl UiStyle {
    /// Creates the default readable pixel-art **Menu Kit** style.
    pub fn new() -> Self {
        UiStyle {
            panel: None,
            item_panel: None,
            font: FontId::BUILTIN,
            padding: 4,
            spacing: 2,
            row_height: 12,
            item_width: 56,
            border: 1,
            slider_width: 48,
            slider_height: 5,
            bg: Color::rgb8(18, 22, 34),
            border_color: Color::rgb8(86, 98, 128),
            item_bg: Color::rgb8(28, 34, 52),
            item_focus_bg: Color::rgb8(48, 62, 92),
            item_active_bg: Color::rgb8(64, 52, 96),
            text: Color::rgb8(216, 224, 240),
            text_focus: Color::WHITE,
            text_muted: Color::rgb8(140, 152, 178),
            accent: Color::rgb8(244, 198, 72),
            danger: Color::rgb8(232, 82, 82),
            panel_tint: Color::WHITE,
            outline: None,
            clip: true,
        }
    }

    pub fn panel(mut self, panel: Panel) -> Self {
        self.panel = Some(panel);
        self
    }

    pub fn item_panel(mut self, panel: Panel) -> Self {
        self.item_panel = Some(panel);
        self
    }

    pub fn font(mut self, font: FontId) -> Self {
        self.font = font;
        self
    }

    pub fn padding(mut self, px: u32) -> Self {
        self.padding = px;
        self
    }

    pub fn spacing(mut self, px: u32) -> Self {
        self.spacing = px;
        self
    }

    pub fn row_height(mut self, px: u32) -> Self {
        self.row_height = px.max(1);
        self
    }

    pub fn item_width(mut self, px: u32) -> Self {
        self.item_width = px.max(1);
        self
    }

    pub fn border(mut self, px: u32) -> Self {
        self.border = px;
        self
    }

    pub fn slider_size(mut self, w: u32, h: u32) -> Self {
        self.slider_width = w.max(4);
        self.slider_height = h.max(1);
        self
    }

    pub fn bg(mut self, color: Color) -> Self {
        self.bg = color;
        self
    }

    pub fn border_color(mut self, color: Color) -> Self {
        self.border_color = color;
        self
    }

    pub fn item_bg(mut self, color: Color) -> Self {
        self.item_bg = color;
        self
    }

    pub fn item_focus_bg(mut self, color: Color) -> Self {
        self.item_focus_bg = color;
        self
    }

    pub fn item_active_bg(mut self, color: Color) -> Self {
        self.item_active_bg = color;
        self
    }

    pub fn text(mut self, color: Color) -> Self {
        self.text = color;
        self
    }

    pub fn text_focus(mut self, color: Color) -> Self {
        self.text_focus = color;
        self
    }

    pub fn text_muted(mut self, color: Color) -> Self {
        self.text_muted = color;
        self
    }

    pub fn accent(mut self, color: Color) -> Self {
        self.accent = color;
        self
    }

    pub fn danger(mut self, color: Color) -> Self {
        self.danger = color;
        self
    }

    pub fn panel_tint(mut self, color: Color) -> Self {
        self.panel_tint = color;
        self
    }

    pub fn outline(mut self, color: Option<Color>) -> Self {
        self.outline = color;
        self
    }

    pub fn clip(mut self, clip: bool) -> Self {
        self.clip = clip;
        self
    }

    /// Container inner content rectangle after subtracting `padding` on all sides.
    pub fn inner_rect(&self, container: Rect) -> Rect {
        let pad = self.padding as i32;
        Rect {
            x: container.x + pad,
            y: container.y + pad,
            w: (container.w - pad * 2).max(0),
            h: (container.h - pad * 2).max(0),
        }
    }

    /// Container interior rectangle clipped by hardware **UI Clip** (inset by border so the
    /// outer border/9-slice rim stays crisp).
    pub fn clip_rect(&self, container: Rect) -> Rect {
        let max_in = (container.w / 2).min(container.h / 2).max(0);
        let inset = if self.panel.is_some() { 1.min(max_in) } else { (self.border as i32).min(max_in) };
        Rect {
            x: container.x + inset,
            y: container.y + inset,
            w: (container.w - inset * 2).max(0),
            h: (container.h - inset * 2).max(0),
        }
    }

    /// Effective row height in integer pixels (always at least 1 px).
    #[inline]
    pub fn effective_row_height(&self) -> i32 {
        self.row_height.max(1) as i32
    }

    /// Total integer pixel height of a `list` control with `visible_rows` visible entries.
    pub fn list_height(&self, has_label: bool, visible_rows: usize) -> i32 {
        let rh = self.effective_row_height();
        let header = if has_label { rh } else { 0 };
        let rows = (visible_rows.max(1) as i32).saturating_mul(rh);
        header.saturating_add(rows).saturating_add(2)
    }

    /// Integer pixel rect for the right-aligned slider value readout inside `item`.
    pub fn slider_value_rect(&self, item: Rect) -> Rect {
        let val_w = 24.min((item.w / 4).max(0));
        Rect {
            x: item.x + (item.w - val_w - 3).max(0),
            y: item.y,
            w: val_w,
            h: item.h,
        }
    }

    /// Integer pixel rect for the interactive slider track inside `item`.
    pub fn slider_track_rect(&self, item: Rect) -> Rect {
        let val = self.slider_value_rect(item);
        let max_track_w = (item.w - val.w - 10).max(4);
        let tw = (self.slider_width as i32).min(max_track_w).max(4);
        let th = (self.slider_height as i32).min((item.h - 2).max(1)).max(1);
        let tx = val.x - tw - 3;
        let ty = item.y + (item.h - th).max(0) / 2;
        Rect { x: tx.max(item.x + 2), y: ty, w: tw, h: th }
    }

    /// Integer pixel rect for the toggle switch indicator box inside `item`.
    pub fn toggle_box_rect(&self, item: Rect) -> Rect {
        let box_h = (item.h - 4).clamp(5, 9);
        let box_w = (box_h * 2).min((item.w - 6).max(6));
        let bx = item.x + (item.w - box_w - 4).max(0);
        let by = item.y + (item.h - box_h).max(0) / 2;
        Rect { x: bx, y: by, w: box_w, h: box_h }
    }

    /// Integer pixel rect for the right-side choice value display `< OPTION >` inside `item`.
    pub fn choice_value_rect(&self, item: Rect) -> Rect {
        let half = (item.w / 2).max(0);
        Rect {
            x: item.x + half,
            y: item.y,
            w: (item.w - half - 3).max(0),
            h: item.h,
        }
    }

    /// Integer pixel rect for the left decrement arrow `<` hit zone of a `choice` row.
    pub fn choice_left_rect(&self, item: Rect) -> Rect {
        let val = self.choice_value_rect(item);
        let arrow_w = 12.min((val.w / 3).max(0)).max(6);
        Rect { x: val.x, y: item.y, w: arrow_w, h: item.h }
    }

    /// Integer pixel rect for the clipped list row viewport (excluding header and scrollbar).
    pub fn list_viewport_rect(&self, item: Rect, has_label: bool) -> Rect {
        let rh = self.effective_row_height();
        let top_off = if has_label { rh + 1 } else { 1 };
        let sb_w = if item.w > LIST_SCROLLBAR_W + 8 { LIST_SCROLLBAR_W } else { 0 };
        Rect {
            x: item.x + 1,
            y: item.y + top_off,
            w: (item.w - 2 - sb_w).max(0),
            h: (item.h - top_off - 1).max(0),
        }
    }

    /// Integer pixel rect for visible row `visible_row` inside a `list` control.
    pub fn list_row_rect(&self, item: Rect, has_label: bool, visible_row: usize) -> Rect {
        let vp = self.list_viewport_rect(item, has_label);
        let rh = self.effective_row_height();
        Rect {
            x: vp.x,
            y: vp.y + (visible_row as i32) * rh,
            w: vp.w,
            h: rh,
        }
    }

    /// Integer pixel rect for the scrollbar strip on the right edge of a `list` control.
    pub fn list_scrollbar_rect(&self, item: Rect, has_label: bool) -> Rect {
        let vp = self.list_viewport_rect(item, has_label);
        let sb_w = (item.w - 2 - vp.w).max(0);
        Rect { x: vp.x + vp.w, y: vp.y, w: sb_w, h: vp.h }
    }

    /// Integer pixel rect for the list scroll-up (`^`) button.
    pub fn list_scroll_up_rect(&self, item: Rect, has_label: bool) -> Rect {
        let sb = self.list_scrollbar_rect(item, has_label);
        Rect { x: sb.x, y: sb.y, w: sb.w, h: sb.h / 2 }
    }

    /// Integer pixel rect for the list scroll-down (`v`) button.
    pub fn list_scroll_down_rect(&self, item: Rect, has_label: bool) -> Rect {
        let sb = self.list_scrollbar_rect(item, has_label);
        let half = sb.h / 2;
        Rect { x: sb.x, y: sb.y + half, w: sb.w, h: (sb.h - half).max(0) }
    }

    /// Integer pixel rect for the editable text box inside a `text_field` row.
    pub fn text_box_rect(&self, item: Rect) -> Rect {
        let label_w = (item.w * 2 / 5).min((item.w - 24).max(0));
        let bx = item.x + label_w + 2;
        let bw = (item.w - label_w - 5).max(8);
        let bh = (item.h - 2).max(1);
        Rect { x: bx, y: item.y + 1, w: bw, h: bh }
    }

    /// Integer pixel rect for the `[SWAP]` action button inside a conflicting `key_capture` row.
    pub fn conflict_swap_rect(&self, item: Rect) -> Rect {
        let btn_w = 28.min((item.w / 4).max(0)).max(16);
        let gap = 2;
        let cancel_x = item.x + (item.w - btn_w - 2).max(0);
        Rect {
            x: cancel_x - (btn_w + gap),
            y: item.y + 1,
            w: btn_w,
            h: (item.h - 2).max(1),
        }
    }

    /// Integer pixel rect for the `[ESC]` / `[CANCEL]` action button inside a conflicting `key_capture` row.
    pub fn conflict_cancel_rect(&self, item: Rect) -> Rect {
        let btn_w = 28.min((item.w / 4).max(0)).max(16);
        Rect {
            x: item.x + (item.w - btn_w - 2).max(0),
            y: item.y + 1,
            w: btn_w,
            h: (item.h - 2).max(1),
        }
    }
}

/// Outcome returned by a `list` control on each step.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ListResult {
    /// `true` when the selected item index changed on this tick/frame.
    pub changed: bool,
    /// `true` when the player confirmed/activated the selected item (`ui_accept` or mouse click).
    pub activated: bool,
}

/// Outcome returned by a `key_capture` row on each step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum KeyCaptureOutcome {
    /// Waiting normally; no rebind occurred on this tick.
    #[default]
    Idle,
    /// Armed and waiting for the next physical key, mouse button, or gamepad button press.
    Capturing,
    /// Rebound `(action, slot)` cleanly with no conflict.
    Rebound(Button),
    /// Captured button conflicted with an existing binding; row is prompting Swap / Cancel.
    Conflict(RebindConflict),
    /// Player confirmed Swap; bindings were swapped on `Input`.
    Swapped { button: Button, conflict: RebindConflict },
    /// Capture or conflict prompt was cancelled without changing bindings.
    Cancelled,
}

/// Outcome returned by a `text_field` control on each step.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct TextFieldResult {
    /// `true` when the text or cursor changed on this tick/frame.
    pub changed: bool,
    /// `true` when the player finished editing and committed (`Enter`, `PadButton::South`, or clicking outside).
    pub submitted: bool,
    /// `true` while the text field is actively capturing typed text.
    pub editing: bool,
}

/// Zero-allocation conflict prompt state kept inside [`MenuState`].
#[derive(Copy, Clone)]
pub struct MenuConflict {
    pub item: usize,
    pub target_slot: usize,
    pub conflict_action: StackStr<32>,
    pub conflict_slot: usize,
    pub button: Button,
    pub select_swap: bool,
}

impl std::fmt::Debug for MenuConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MenuConflict")
            .field("item", &self.item)
            .field("target_slot", &self.target_slot)
            .field("conflict_action", &self.conflict_action.as_str())
            .field("conflict_slot", &self.conflict_slot)
            .field("button", &self.button)
            .field("select_swap", &self.select_swap)
            .finish()
    }
}

impl PartialEq for MenuConflict {
    fn eq(&self, other: &Self) -> bool {
        self.item == other.item
            && self.target_slot == other.target_slot
            && self.conflict_action.as_str() == other.conflict_action.as_str()
            && self.conflict_slot == other.conflict_slot
            && self.button == other.button
            && self.select_swap == other.select_swap
    }
}

impl Eq for MenuConflict {}

/// Persistent immediate-mode state for one menu screen.
///
/// Store one `MenuState` per menu screen in game state (or reset via [`MenuState::reset`] when
/// changing screens). Fixed-size `Copy`, zero heap allocations.
#[derive(Copy, Clone, Debug)]
pub struct MenuState {
    focus: usize,
    item_count: usize,
    active_slider: Option<usize>,
    editing_text: Option<usize>,
    capturing_row: Option<usize>,
    conflict: Option<MenuConflict>,
    list_scroll: [u16; MAX_MENU_ITEMS],
    item_rects: [Rect; MAX_MENU_ITEMS],
    row_groups: [u8; MAX_MENU_ITEMS],
    prev_stick: [i8; 2],
    prev_mouse: Vec2,
    has_prev_mouse: bool,
    back_pressed: bool,
}

impl Default for MenuState {
    fn default() -> Self {
        Self::new()
    }
}

impl MenuState {
    /// Creates a fresh menu state focused on control `0`.
    pub const fn new() -> Self {
        MenuState {
            focus: 0,
            item_count: 0,
            active_slider: None,
            editing_text: None,
            capturing_row: None,
            conflict: None,
            list_scroll: [0; MAX_MENU_ITEMS],
            item_rects: [Rect { x: 0, y: 0, w: 0, h: 0 }; MAX_MENU_ITEMS],
            row_groups: [0; MAX_MENU_ITEMS],
            prev_stick: [0, 0],
            prev_mouse: Vec2::ZERO,
            has_prev_mouse: false,
            back_pressed: false,
        }
    }

    /// Resets focus, scroll offsets, and any active text-edit/capture/conflict modal state.
    pub fn reset(&mut self) {
        let prev_mouse = self.prev_mouse;
        let has_prev_mouse = self.has_prev_mouse;
        *self = Self::new();
        self.prev_mouse = prev_mouse;
        self.has_prev_mouse = has_prev_mouse;
    }

    /// Currently focused control index (`0..item_count`).
    pub fn focus(&self) -> usize {
        self.focus
    }

    /// Sets the focused control index directly.
    pub fn set_focus(&mut self, index: usize) {
        self.focus = index;
    }

    /// Number of focusable controls recorded on the last pass.
    pub fn item_count(&self) -> usize {
        self.item_count
    }

    /// Integer pixel rectangle recorded for control `index` on the last pass, if any.
    pub fn item_rect(&self, index: usize) -> Option<Rect> {
        (index < self.item_count && index < MAX_MENU_ITEMS).then(|| self.item_rects[index])
    }

    /// Returns `true` when `ui_back` was pressed on the last pass and not consumed by an
    /// active text-edit or key-capture conflict prompt.
    pub fn back_pressed(&self) -> bool {
        self.back_pressed
    }

    /// Index of the `text_field` currently in edit mode, if any.
    pub fn editing_text(&self) -> Option<usize> {
        self.editing_text
    }

    /// Index of the `key_capture` row currently armed for input capture, if any.
    pub fn capturing_row(&self) -> Option<usize> {
        self.capturing_row
    }

    /// Active key-capture conflict prompt, if any.
    pub fn conflict(&self) -> Option<&MenuConflict> {
        self.conflict.as_ref()
    }

    /// Index of the `slider` currently being dragged by the mouse, if any.
    pub fn active_slider(&self) -> Option<usize> {
        self.active_slider
    }

    /// Current top visible row scroll offset for a `list` control at `item_index`.
    pub fn list_scroll(&self, item_index: usize) -> usize {
        self.list_scroll.get(item_index).copied().unwrap_or(0) as usize
    }

    /// Returns `true` while a modal control (text edit, key capture, or conflict prompt) is active.
    pub fn is_modal(&self) -> bool {
        self.editing_text.is_some() || self.capturing_row.is_some() || self.conflict.is_some()
    }

    /// Hashes deterministic menu focus and scroll state into `hash`.
    pub fn hash_into(&self, hash: &mut StateHash) {
        hash.write(&(self.focus as u64).to_le_bytes());
        hash.write(&(self.item_count as u64).to_le_bytes());
        hash.write(&(self.editing_text.map_or(u64::MAX, |i| i as u64)).to_le_bytes());
        hash.write(&(self.capturing_row.map_or(u64::MAX, |i| i as u64)).to_le_bytes());
        for i in 0..self.item_count.min(MAX_MENU_ITEMS) {
            hash.write(&self.list_scroll[i].to_le_bytes());
        }
    }
}

/// Deterministic integer-pixel layout cursor shared identically by pure-CPU `Menu` and
/// `Frame` rendering scopes (Rule R3).
#[doc(hidden)]
#[derive(Copy, Clone, Debug)]
pub struct MenuCursor {
    pub container: Rect,
    pub inner: Rect,
    pub direction: MenuDirection,
    pub style: UiStyle,
    pub cursor_x: i32,
    pub cursor_y: i32,
    pub sub_row: Option<SubRowCursor>,
}

#[doc(hidden)]
#[derive(Copy, Clone, Debug)]
pub struct SubRowCursor {
    pub x: i32,
    pub y: i32,
    pub total_w: i32,
    pub count: usize,
    pub index: usize,
    pub height: i32,
}

impl MenuCursor {
    pub fn new(container: Rect, direction: MenuDirection, style: UiStyle) -> Self {
        let inner = style.inner_rect(container);
        MenuCursor {
            container,
            inner,
            direction,
            style,
            cursor_x: inner.x,
            cursor_y: inner.y,
            sub_row: None,
        }
    }

    /// Allocates the next control rectangle of height `height` (in `Column` mode) or standard
    /// item width (in `Row` mode).
    pub fn next_rect(&mut self, height: i32) -> Rect {
        let spacing = self.style.spacing as i32;
        if let Some(sr) = &mut self.sub_row {
            let count = sr.count.max(1) as i32;
            let gaps = spacing * (count - 1);
            let cell_w = ((sr.total_w - gaps).max(0)) / count;
            let idx = sr.index as i32;
            let x = sr.x + idx * (cell_w + spacing);
            let w = if sr.index + 1 == sr.count {
                (sr.x + sr.total_w - x).max(0)
            } else {
                cell_w
            };
            sr.index += 1;
            return Rect { x, y: sr.y, w, h: sr.height };
        }
        match self.direction {
            MenuDirection::Column => {
                let r = Rect { x: self.cursor_x, y: self.cursor_y, w: self.inner.w, h: height };
                self.cursor_y += height + spacing;
                r
            }
            MenuDirection::Row => {
                let remaining = (self.inner.x + self.inner.w - self.cursor_x).max(0);
                let w = (self.style.item_width as i32).min(remaining);
                let h = height.min(self.inner.h);
                let r = Rect { x: self.cursor_x, y: self.cursor_y, w, h };
                self.cursor_x += w + spacing;
                r
            }
        }
    }

    pub fn next_row_rect(&mut self) -> Rect {
        self.next_rect(self.style.effective_row_height())
    }

    pub fn next_separator_rect(&mut self) -> Rect {
        let spacing = self.style.spacing as i32;
        match self.direction {
            MenuDirection::Column => {
                let h = spacing * 2 + 1;
                let r = Rect { x: self.cursor_x, y: self.cursor_y + spacing, w: self.inner.w, h: 1 };
                self.cursor_y += h;
                r
            }
            MenuDirection::Row => {
                let w = spacing * 2 + 1;
                let r = Rect { x: self.cursor_x + spacing, y: self.cursor_y, w: 1, h: self.inner.h };
                self.cursor_x += w;
                r
            }
        }
    }

    pub fn begin_sub_row(&mut self, count: usize) -> Option<SubRowCursor> {
        let count = count.max(1);
        let h = self.style.effective_row_height();
        let prev = self.sub_row.replace(SubRowCursor {
            x: self.cursor_x,
            y: self.cursor_y,
            total_w: self.inner.w,
            count,
            index: 0,
            height: h,
        });
        prev
    }

    pub fn end_sub_row(&mut self, prev: Option<SubRowCursor>) {
        if let Some(sr) = self.sub_row {
            self.cursor_y += sr.height + self.style.spacing as i32;
        }
        self.sub_row = prev;
    }
}

/// Pure-CPU snapshot of UI actions and mouse state for one menu frame (`Copy`, zero alloc).
#[doc(hidden)]
#[derive(Copy, Clone, Debug)]
pub struct NavFrame {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub accept: bool,
    pub back: bool,
    pub enter_or_south: bool,
    pub escape_or_east: bool,
    pub mouse_pos: Vec2,
    pub mouse_moved: bool,
    pub mouse_pressed: bool,
    pub mouse_down: bool,
}

fn quantize_stick(val: f32, prev: i8) -> i8 {
    if !val.is_finite() {
        return 0;
    }
    if val >= STICK_ON || (prev > 0 && val > STICK_OFF) {
        1
    } else if val <= -STICK_ON || (prev < 0 && val < -STICK_OFF) {
        -1
    } else {
        0
    }
}

fn ui_action_pressed(input: &Input, action: &str, fallback_keys: &[Key], fallback_pad: PadButton, stick_edge: bool) -> bool {
    if input.has_action(action) {
        input.pressed(action) || stick_edge
    } else {
        fallback_keys.iter().any(|&k| input.key_pressed(k)) || input.pad_pressed(fallback_pad) || stick_edge
    }
}

impl NavFrame {
    pub fn sample(input: &Input, state: &mut MenuState) -> Self {
        let sx = quantize_stick(input.pad_axis(PadAxis::LeftX), state.prev_stick[0]);
        let sy = quantize_stick(input.pad_axis(PadAxis::LeftY), state.prev_stick[1]);
        let stick_left = sx < 0 && state.prev_stick[0] >= 0;
        let stick_right = sx > 0 && state.prev_stick[0] <= 0;
        let stick_up = sy < 0 && state.prev_stick[1] >= 0;
        let stick_down = sy > 0 && state.prev_stick[1] <= 0;
        state.prev_stick = [sx, sy];

        let mouse_pos = input.mouse_screen();
        let mouse_moved = state.has_prev_mouse && (mouse_pos - state.prev_mouse).length_squared() > 0.0;
        state.prev_mouse = mouse_pos;
        state.has_prev_mouse = true;

        let up = ui_action_pressed(input, UI_UP, &[Key::Up, Key::W], PadButton::DPadUp, stick_up);
        let down = ui_action_pressed(input, UI_DOWN, &[Key::Down, Key::S], PadButton::DPadDown, stick_down);
        let left = ui_action_pressed(input, UI_LEFT, &[Key::Left, Key::A], PadButton::DPadLeft, stick_left);
        let right = ui_action_pressed(input, UI_RIGHT, &[Key::Right, Key::D], PadButton::DPadRight, stick_right);
        let accept = ui_action_pressed(input, UI_ACCEPT, &[Key::Enter, Key::Space], PadButton::South, false);
        let back = ui_action_pressed(input, UI_BACK, &[Key::Escape], PadButton::East, false);

        NavFrame {
            up,
            down,
            left,
            right,
            accept,
            back,
            enter_or_south: input.key_pressed(Key::Enter) || input.pad_pressed(PadButton::South),
            escape_or_east: input.key_pressed(Key::Escape) || input.pad_pressed(PadButton::East) || (input.has_action(UI_BACK) && input.pressed(UI_BACK)),
            mouse_pos,
            mouse_moved,
            mouse_pressed: input.mouse_pressed(MouseButton::Left),
            mouse_down: input.mouse_down(MouseButton::Left),
        }
    }
}

/// Returns `true` when `p` lies inside the integer pixel rectangle `r`.
#[inline]
pub fn rect_contains(r: Rect, p: Vec2) -> bool {
    if !p.is_finite() || r.w <= 0 || r.h <= 0 {
        return false;
    }
    let x0 = r.x as f32;
    let y0 = r.y as f32;
    p.x >= x0 && p.x < x0 + r.w as f32 && p.y >= y0 && p.y < y0 + r.h as f32
}

/// Snaps `raw` onto discrete `step` increments from `min` and clamps to `[min, max]`.
/// Shared by keyboard, gamepad, and mouse slider inputs for bit-identical parity.
pub fn snap_slider(raw: f32, min: f32, max: f32, step: f32) -> f32 {
    if !min.is_finite() {
        return 0.0;
    }
    if !max.is_finite() || max <= min {
        return min;
    }
    let clamped = if raw.is_finite() { raw.clamp(min, max) } else { min };
    if step.is_finite() && step > 0.0 {
        let n = ((clamped - min) / step).round();
        (min + n * step).clamp(min, max)
    } else {
        clamped
    }
}

/// Pure-CPU per-pass coordinator shared by [`Menu`] and `Frame`'s interactive menu scopes.
#[doc(hidden)]
pub struct MenuCore<'s> {
    pub state: &'s mut MenuState,
    pub cursor: MenuCursor,
    pub nav: NavFrame,
    pub next_item: usize,
    pub current_group: u8,
    pub next_group: u8,
    pub nav_prev_pending: bool,
    pub nav_next_pending: bool,
    pub sub_left_pending: bool,
    pub sub_right_pending: bool,
    pub modal_at_start: bool,
    pub back_consumed: bool,
    pub mouse_claimed_focus: bool,
    pub finished: bool,
}

impl<'s> MenuCore<'s> {
    pub fn begin(container: Rect, direction: MenuDirection, style: UiStyle, state: &'s mut MenuState, input: &Input) -> Self {
        let nav = NavFrame::sample(input, state);
        if !nav.mouse_down {
            state.active_slider = None;
        }
        state.back_pressed = false;
        let modal_at_start = state.is_modal();
        let (nav_prev_pending, nav_next_pending, sub_left_pending, sub_right_pending) = if modal_at_start {
            (false, false, false, false)
        } else {
            match direction {
                MenuDirection::Column => (nav.up, nav.down, nav.left, nav.right),
                MenuDirection::Row => (nav.left, nav.right, false, false),
            }
        };
        MenuCore {
            state,
            cursor: MenuCursor::new(container, direction, style),
            nav,
            next_item: 0,
            current_group: 0,
            next_group: 1,
            nav_prev_pending,
            nav_next_pending,
            sub_left_pending,
            sub_right_pending,
            modal_at_start,
            back_consumed: modal_at_start,
            mouse_claimed_focus: false,
            finished: false,
        }
    }

    #[inline]
    pub fn style(&self) -> &UiStyle {
        &self.cursor.style
    }

    fn alloc_item(&mut self, height: i32) -> (usize, Rect, bool, bool, bool) {
        let idx = self.next_item;
        self.next_item += 1;
        let rect = self.cursor.next_rect(height);
        let group = if self.cursor.sub_row.is_some() {
            self.current_group
        } else {
            let g = self.next_group;
            self.next_group = self.next_group.wrapping_add(1).max(1);
            g
        };
        if idx < MAX_MENU_ITEMS {
            self.state.item_rects[idx] = rect;
            self.state.row_groups[idx] = group;
        }
        let hovered = rect_contains(rect, self.nav.mouse_pos);
        let can_mouse_focus = !self.modal_at_start && self.state.active_slider.is_none();
        if can_mouse_focus && hovered && (self.nav.mouse_moved || self.nav.mouse_pressed) {
            self.state.focus = idx;
            self.mouse_claimed_focus = true;
        }
        let focused = self.state.focus == idx;
        let clicked = can_mouse_focus && hovered && self.nav.mouse_pressed;
        (idx, rect, focused, hovered, clicked)
    }

    fn dec_pressed(&self) -> bool {
        match self.cursor.direction {
            MenuDirection::Column => self.nav.left,
            MenuDirection::Row => self.nav.down,
        }
    }

    fn inc_pressed(&self) -> bool {
        match self.cursor.direction {
            MenuDirection::Column => self.nav.right,
            MenuDirection::Row => self.nav.up,
        }
    }

    fn choice_dec_pressed(&self) -> bool {
        match self.cursor.direction {
            MenuDirection::Column => self.nav.left,
            MenuDirection::Row => self.nav.up,
        }
    }

    fn choice_inc_pressed(&self) -> bool {
        match self.cursor.direction {
            MenuDirection::Column => self.nav.right,
            MenuDirection::Row => self.nav.down,
        }
    }

    pub fn heading_rect(&mut self) -> Rect {
        self.cursor.next_row_rect()
    }

    pub fn separator_rect(&mut self) -> Rect {
        self.cursor.next_separator_rect()
    }

    pub fn button(&mut self) -> (usize, Rect, bool) {
        let (idx, rect, focused, _hovered, clicked) = self.alloc_item(self.cursor.style.effective_row_height());
        let activated = if self.modal_at_start {
            false
        } else {
            clicked || (focused && self.nav.accept)
        };
        (idx, rect, activated)
    }

    pub fn toggle(&mut self, value: &mut bool) -> (usize, Rect, bool) {
        let (idx, rect, focused, _hovered, clicked) = self.alloc_item(self.cursor.style.effective_row_height());
        if self.modal_at_start {
            return (idx, rect, false);
        }
        let in_sub_row = self.cursor.sub_row.is_some();
        let adjust = focused && !in_sub_row && (self.dec_pressed() || self.inc_pressed());
        if clicked || (focused && self.nav.accept) || adjust {
            *value = !*value;
            if adjust {
                self.sub_left_pending = false;
                self.sub_right_pending = false;
            }
            return (idx, rect, true);
        }
        (idx, rect, false)
    }

    pub fn slider(&mut self, value: &mut f32, min: f32, max: f32, step: f32) -> (usize, Rect, bool) {
        let (idx, rect, focused, _hovered, clicked) = self.alloc_item(self.cursor.style.effective_row_height());
        let old = *value;
        let effective_step = if step.is_finite() && step > 0.0 {
            step
        } else if min.is_finite() && max.is_finite() && max > min {
            (max - min) * 0.1
        } else {
            0.0
        };
        if self.modal_at_start {
            return (idx, rect, false);
        }
        if clicked {
            self.state.active_slider = Some(idx);
        }
        let dragging = self.state.active_slider == Some(idx) && self.nav.mouse_down;
        if dragging {
            let track = self.cursor.style.slider_track_rect(rect);
            let t = if track.w > 0 {
                ((self.nav.mouse_pos.x - track.x as f32) / track.w as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let raw = min + t * (max - min);
            *value = snap_slider(raw, min, max, step);
        } else if focused {
            if self.dec_pressed() {
                *value = snap_slider(*value - effective_step, min, max, step);
                self.sub_left_pending = false;
            } else if self.inc_pressed() {
                *value = snap_slider(*value + effective_step, min, max, step);
                self.sub_right_pending = false;
            }
        }
        (idx, rect, old.is_nan() != value.is_nan() || (*value - old).abs() > f32::EPSILON)
    }

    pub fn choice(&mut self, option_count: usize, selected: &mut usize) -> (usize, Rect, bool) {
        let (idx, rect, focused, _hovered, clicked) = self.alloc_item(self.cursor.style.effective_row_height());
        if option_count == 0 {
            *selected = 0;
            return (idx, rect, false);
        }
        if *selected >= option_count {
            *selected = option_count - 1;
        }
        if self.modal_at_start {
            return (idx, rect, false);
        }
        let old = *selected;
        if clicked {
            let left_hit = self.cursor.style.choice_left_rect(rect);
            if rect_contains(left_hit, self.nav.mouse_pos) {
                *selected = (*selected + option_count - 1) % option_count;
            } else {
                *selected = (*selected + 1) % option_count;
            }
        } else if focused {
            if self.choice_dec_pressed() {
                *selected = (*selected + option_count - 1) % option_count;
                self.sub_left_pending = false;
            } else if self.choice_inc_pressed() || self.nav.accept {
                *selected = (*selected + 1) % option_count;
                self.sub_right_pending = false;
            }
        }
        (idx, rect, *selected != old)
    }

    pub fn list(&mut self, has_label: bool, item_count: usize, visible_rows: usize, selected: &mut usize) -> (usize, Rect, ListResult) {
        let vis = visible_rows.max(1);
        let h = self.cursor.style.list_height(has_label, vis);
        let (idx, rect, focused, _hovered, clicked) = self.alloc_item(h);
        if item_count == 0 {
            *selected = 0;
            if idx < MAX_MENU_ITEMS {
                self.state.list_scroll[idx] = 0;
            }
            return (idx, rect, ListResult::default());
        }
        if *selected >= item_count {
            *selected = item_count - 1;
        }
        let max_scroll = item_count.saturating_sub(vis);
        let mut scroll = if idx < MAX_MENU_ITEMS {
            (self.state.list_scroll[idx] as usize).min(max_scroll)
        } else {
            0
        };
        let mut res = ListResult::default();

        if !self.modal_at_start {
            if clicked {
                let up_rect = self.cursor.style.list_scroll_up_rect(rect, has_label);
                let down_rect = self.cursor.style.list_scroll_down_rect(rect, has_label);
                if item_count > vis && rect_contains(up_rect, self.nav.mouse_pos) {
                    scroll = scroll.saturating_sub(1);
                } else if item_count > vis && rect_contains(down_rect, self.nav.mouse_pos) {
                    scroll = (scroll + 1).min(max_scroll);
                } else {
                    for r in 0..vis {
                        let row_idx = scroll + r;
                        if row_idx >= item_count {
                            break;
                        }
                        let row_rect = self.cursor.style.list_row_rect(rect, has_label, r);
                        if rect_contains(row_rect, self.nav.mouse_pos) {
                            res.changed = *selected != row_idx;
                            *selected = row_idx;
                            res.activated = true;
                            break;
                        }
                    }
                }
            } else if focused {
                if self.nav.up {
                    if *selected > 0 {
                        *selected -= 1;
                        res.changed = true;
                        self.nav_prev_pending = false;
                        if *selected < scroll {
                            scroll = *selected;
                        }
                    }
                } else if self.nav.down {
                    if *selected + 1 < item_count {
                        *selected += 1;
                        res.changed = true;
                        self.nav_next_pending = false;
                        if *selected >= scroll + vis {
                            scroll = *selected + 1 - vis;
                        }
                    }
                } else if self.nav.accept {
                    res.activated = true;
                }
            }
        }

        if idx < MAX_MENU_ITEMS {
            self.state.list_scroll[idx] = scroll.min(u16::MAX as usize) as u16;
        }
        (idx, rect, res)
    }

    pub fn key_capture(&mut self, action: &str, slot: usize, input: &mut Input) -> (usize, Rect, KeyCaptureOutcome) {
        let (idx, rect, focused, _hovered, clicked) = self.alloc_item(self.cursor.style.effective_row_height());

        // 1. Active conflict prompt on this row.
        if let Some(mut conf) = self.state.conflict
            && conf.item == idx
        {
            if self.nav.left || self.nav.right {
                conf.select_swap = !conf.select_swap;
                self.state.conflict = Some(conf);
            }
            let swap_rect = self.cursor.style.conflict_swap_rect(rect);
            let cancel_rect = self.cursor.style.conflict_cancel_rect(rect);
            let click_swap = self.nav.mouse_pressed && rect_contains(swap_rect, self.nav.mouse_pos);
            let click_cancel = self.nav.mouse_pressed && (rect_contains(cancel_rect, self.nav.mouse_pos) || !rect_contains(rect, self.nav.mouse_pos));
            if self.nav.escape_or_east || click_cancel || (self.nav.accept && !conf.select_swap) {
                self.state.conflict = None;
                self.back_consumed = true;
                return (idx, rect, KeyCaptureOutcome::Cancelled);
            }
            if click_swap || (self.nav.accept && conf.select_swap) {
                self.state.conflict = None;
                let swapped = input.swap_rebind(action, conf.target_slot, conf.button);
                let reported = swapped.unwrap_or_else(|| RebindConflict {
                    action: conf.conflict_action.as_str().to_string(),
                    slot: conf.conflict_slot,
                    button: conf.button,
                });
                return (idx, rect, KeyCaptureOutcome::Swapped { button: conf.button, conflict: reported });
            }
            return (idx, rect, KeyCaptureOutcome::Idle);
        }

        // 2. Active capture on this row.
        if self.state.capturing_row == Some(idx) {
            if let Some(button) = input.capture() {
                self.state.capturing_row = None;
                if button == Button::Key(Key::Escape) {
                    return (idx, rect, KeyCaptureOutcome::Cancelled);
                }
                match input.rebind(action, slot, button) {
                    Ok(()) => return (idx, rect, KeyCaptureOutcome::Rebound(button)),
                    Err(conflict) => {
                        let mut act = StackStr::<32>::new();
                        let _ = write!(act, "{}", conflict.action);
                        self.state.conflict = Some(MenuConflict {
                            item: idx,
                            target_slot: slot,
                            conflict_action: act,
                            conflict_slot: conflict.slot,
                            button: conflict.button,
                            select_swap: true,
                        });
                        return (idx, rect, KeyCaptureOutcome::Conflict(conflict));
                    }
                }
            }
            return (idx, rect, KeyCaptureOutcome::Capturing);
        }

        // 3. Idle: trigger capture on ui_accept or mouse click.
        if !self.modal_at_start && (clicked || (focused && self.nav.accept)) {
            self.state.capturing_row = Some(idx);
            let _ = input.capture();
            return (idx, rect, KeyCaptureOutcome::Capturing);
        }
        (idx, rect, KeyCaptureOutcome::Idle)
    }

    pub fn text_field(&mut self, field: &mut TextField, input: &Input) -> (usize, Rect, TextFieldResult) {
        let (idx, rect, focused, _hovered, clicked) = self.alloc_item(self.cursor.style.effective_row_height());

        if self.state.editing_text == Some(idx) {
            let clicked_outside = self.nav.mouse_pressed && !rect_contains(rect, self.nav.mouse_pos);
            if self.nav.escape_or_east {
                self.state.editing_text = None;
                self.back_consumed = true;
                return (idx, rect, TextFieldResult { changed: false, submitted: false, editing: false });
            }
            if self.nav.enter_or_south || clicked_outside {
                self.state.editing_text = None;
                return (idx, rect, TextFieldResult { changed: false, submitted: true, editing: false });
            }
            let changed = field.update(input);
            return (idx, rect, TextFieldResult { changed, submitted: false, editing: true });
        }

        if !self.modal_at_start && (clicked || (focused && self.nav.accept)) {
            self.state.editing_text = Some(idx);
            return (idx, rect, TextFieldResult { changed: false, submitted: false, editing: true });
        }
        (idx, rect, TextFieldResult::default())
    }

    pub fn begin_sub_row(&mut self, count: usize) -> (Option<SubRowCursor>, u8) {
        let prev_group = self.current_group;
        let g = self.next_group;
        self.next_group = self.next_group.wrapping_add(1).max(1);
        self.current_group = g;
        let prev_sr = self.cursor.begin_sub_row(count);
        (prev_sr, prev_group)
    }

    pub fn end_sub_row(&mut self, prev: (Option<SubRowCursor>, u8)) {
        self.cursor.end_sub_row(prev.0);
        self.current_group = prev.1;
    }

    pub fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        let count = self.next_item;
        self.state.item_count = count;
        if count == 0 {
            self.state.focus = 0;
        } else if self.state.focus >= count {
            self.state.focus = count - 1;
        }
        if self.state.active_slider.is_some_and(|i| i >= count) {
            self.state.active_slider = None;
        }
        if self.state.editing_text.is_some_and(|i| i >= count) {
            self.state.editing_text = None;
        }
        if self.state.capturing_row.is_some_and(|i| i >= count) {
            self.state.capturing_row = None;
        }
        if self.state.conflict.is_some_and(|c| c.item >= count) {
            self.state.conflict = None;
        }

        if !self.modal_at_start && !self.mouse_claimed_focus && count > 0 {
            let cur = self.state.focus;
            let cur_group = if cur < MAX_MENU_ITEMS { self.state.row_groups[cur] } else { 0 };
            let group_bounds = |g: u8| -> (usize, usize) {
                let lim = count.min(MAX_MENU_ITEMS);
                let mut start = cur;
                while start > 0 && self.state.row_groups[start - 1] == g {
                    start -= 1;
                }
                let mut end = cur + 1;
                while end < lim && self.state.row_groups[end] == g {
                    end += 1;
                }
                (start, end)
            };

            if self.cursor.direction == MenuDirection::Column && cur_group != 0 {
                let (g_start, g_end) = group_bounds(cur_group);
                if g_end - g_start > 1 {
                    if self.sub_left_pending {
                        self.state.focus = if cur > g_start { cur - 1 } else { g_end - 1 };
                    } else if self.sub_right_pending {
                        self.state.focus = if cur + 1 < g_end { cur + 1 } else { g_start };
                    }
                }
                if self.nav_prev_pending {
                    let prev_idx = if g_start > 0 { g_start - 1 } else { count - 1 };
                    let pg = if prev_idx < MAX_MENU_ITEMS { self.state.row_groups[prev_idx] } else { 0 };
                    let mut p_start = prev_idx;
                    while p_start > 0 && pg != 0 && self.state.row_groups[p_start - 1] == pg {
                        p_start -= 1;
                    }
                    self.state.focus = p_start;
                } else if self.nav_next_pending {
                    self.state.focus = if g_end < count { g_end } else { 0 };
                }
            } else if self.nav_prev_pending {
                self.state.focus = (cur + count - 1) % count;
            } else if self.nav_next_pending {
                self.state.focus = (cur + 1) % count;
            }
        }

        if self.nav.back && !self.back_consumed {
            self.state.back_pressed = true;
        }
    }
}

impl Drop for MenuCore<'_> {
    fn drop(&mut self) {
        self.finish();
    }
}

/// Pure-CPU immediate-mode menu controller for `Game::update` and headless simulation tests.
///
/// Drives focus navigation, hit-testing, and all 7 **Menu Kit** controls (`button`, `toggle`,
/// `slider`, `choice`, `list`, `key_capture`, `text_field`) with zero GPU dependency and zero
/// steady-state heap allocations. Pair with `Frame::menu_column` / `Frame::menu_row` in
/// `Game::draw`.
pub struct Menu<'a> {
    core: MenuCore<'a>,
    input: &'a mut Input,
}

impl<'a> Menu<'a> {
    /// Begins a vertical column menu inside `rect`.
    pub fn column(rect: Rect, style: &UiStyle, state: &'a mut MenuState, input: &'a mut Input) -> Self {
        Self::new(rect, MenuDirection::Column, style, state, input)
    }

    /// Begins a horizontal row menu inside `rect`.
    pub fn row(rect: Rect, style: &UiStyle, state: &'a mut MenuState, input: &'a mut Input) -> Self {
        Self::new(rect, MenuDirection::Row, style, state, input)
    }

    /// Begins a menu in `direction` inside `rect`.
    pub fn new(rect: Rect, direction: MenuDirection, style: &UiStyle, state: &'a mut MenuState, input: &'a mut Input) -> Self {
        let core = MenuCore::begin(rect, direction, *style, state, input);
        Menu { core, input }
    }

    /// Non-focusable heading or **Rich Text** label row (advances layout identically to `FrameMenu::heading`).
    pub fn heading(&mut self, _text: &str) {
        let _ = self.core.heading_rect();
    }

    /// Non-focusable inline button-hint row (advances layout identically to `FrameMenu::hint`).
    pub fn hint(&mut self, _template: &str) {
        let _ = self.core.heading_rect();
    }

    /// Non-focusable visual separator (advances layout identically to `FrameMenu::separator`).
    pub fn separator(&mut self) {
        let _ = self.core.separator_rect();
    }

    /// Focusable push button. Returns `true` when activated (`ui_accept` or mouse click).
    pub fn button(&mut self, _label: &str) -> bool {
        self.core.button().2
    }

    /// Focusable boolean toggle. Flips `value` and returns `true` when toggled.
    pub fn toggle(&mut self, _label: &str, value: &mut bool) -> bool {
        self.core.toggle(value).2
    }

    /// Focusable stepped slider clamped to `[min, max]`. Returns `true` when `value` changed.
    pub fn slider(&mut self, _label: &str, value: &mut f32, min: f32, max: f32, step: f32) -> bool {
        self.core.slider(value, min, max, step).2
    }

    /// Focusable multi-option selector cycling `selected` through `0..options.len()`. Returns `true` when changed.
    pub fn choice(&mut self, _label: &str, options: &[&str], selected: &mut usize) -> bool {
        self.core.choice(options.len(), selected).2
    }

    /// Focusable scrollable list displaying `visible_rows` entries at a time.
    pub fn list(&mut self, label: &str, items: &[&str], visible_rows: usize, selected: &mut usize) -> ListResult {
        self.core.list(!label.is_empty(), items.len(), visible_rows, selected).2
    }

    /// Focusable key-capture row integrated with `Input::capture`, `rebind`, and `swap_rebind`.
    pub fn key_capture(&mut self, _label: &str, action: &str, slot: usize) -> KeyCaptureOutcome {
        self.core.key_capture(action, slot, self.input).2
    }

    /// Focusable single-line Unicode text input integrated with [`TextField`] and `Input::text`.
    pub fn text_field(&mut self, _label: &str, field: &mut TextField) -> TextFieldResult {
        self.core.text_field(field, self.input).2
    }

    /// Lays out `count` sibling controls horizontally within one row of a column menu.
    pub fn inline_row<R>(&mut self, count: usize, f: impl FnOnce(&mut Menu<'a>) -> R) -> R {
        let saved = self.core.begin_sub_row(count);
        let r = f(self);
        self.core.end_sub_row(saved);
        r
    }

    /// Returns `true` if `ui_back` was pressed and not consumed by an active modal control.
    pub fn back_pressed(&self) -> bool {
        self.core.nav.back && !self.core.back_consumed
    }

    /// Current focused control index.
    pub fn focus(&self) -> usize {
        self.core.state.focus()
    }
}

#[allow(dead_code)]
fn _assert_copy_types() {
    fn is_copy<T: Copy>() {}
    is_copy::<UiStyle>();
    is_copy::<MenuState>();
    is_copy::<MenuDirection>();
    is_copy::<ListResult>();
    is_copy::<TextFieldResult>();
    is_copy::<MenuConflict>();
}
