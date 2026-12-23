//! Immediate-mode **Menu Kit** rendering and interactive scopes on [`Frame`] (ADR-0016,
//! SPEC.md section 8.9).
//!
//! Renders over existing 9-slice panels (`Frame::ui_panel`), **Rich Text**
//! (`Frame::ui_rich_text_box`), and hardware **UI Clip** (`Frame::ui_clip` / `with_ui_clip`)
//! with a readable built-in pixel skin overridable via a single [`UiStyle`]. All geometry stays
//! on integer pixel coordinates (Rule R3) and allocates zero heap bytes per frame once warm
//! (Rule R4).

use super::atlas::Sprite;
use super::font::Align;
use super::frame::Frame;
use super::rich_text::RichTextStyle;
use glam::Vec2;
use voidlith_sim::assets::Rect;
use voidlith_sim::color::Color;
use voidlith_sim::input::{Input, TextField};
use voidlith_sim::menu::{MenuConflict, MenuCore, MenuCursor};
use voidlith_sim::types::StackStr;
use std::fmt::Write as _;

pub use voidlith_sim::menu::{
    KeyCaptureOutcome, ListResult, MAX_MENU_ITEMS, Menu, MenuDirection, MenuState, TextFieldResult,
    UI_ACCEPT, UI_BACK, UI_DOWN, UI_LEFT, UI_RIGHT, UI_UP, UiStyle,
};

#[inline]
fn rect_min(r: Rect) -> Vec2 {
    Vec2::new(r.x as f32, r.y as f32)
}

#[inline]
fn rect_size(r: Rect) -> Vec2 {
    Vec2::new(r.w.max(0) as f32, r.h.max(0) as f32)
}

fn draw_rect(frame: &mut Frame<'_>, rect: Rect, color: Color) {
    if rect.w <= 0 || rect.h <= 0 {
        return;
    }
    frame
        .ui_sprite(Sprite::WHITE, rect_min(rect))
        .scale(rect.w as f32, rect.h as f32)
        .tint(color);
}

fn draw_border(frame: &mut Frame<'_>, rect: Rect, thickness: i32, color: Color) {
    let b = thickness.min(rect.w / 2).min(rect.h / 2);
    if b <= 0 || rect.w <= 0 || rect.h <= 0 {
        return;
    }
    // Top, bottom, left, right non-overlapping whole-pixel strips.
    draw_rect(frame, Rect { x: rect.x, y: rect.y, w: rect.w, h: b }, color);
    draw_rect(frame, Rect { x: rect.x, y: rect.y + rect.h - b, w: rect.w, h: b }, color);
    let mid_h = (rect.h - b * 2).max(0);
    if mid_h > 0 {
        draw_rect(frame, Rect { x: rect.x, y: rect.y + b, w: b, h: mid_h }, color);
        draw_rect(frame, Rect { x: rect.x + rect.w - b, y: rect.y + b, w: b, h: mid_h }, color);
    }
}

fn begin_container(frame: &mut Frame<'_>, rect: Rect, style: &UiStyle) -> bool {
    if style.clip {
        frame.ui_clip(rect_min(rect), rect_size(rect));
    }
    if let Some(panel) = style.panel {
        frame.ui_panel(&panel, rect).tint(style.panel_tint);
    } else {
        draw_rect(frame, rect, style.bg);
        draw_border(frame, rect, style.border as i32, style.border_color);
    }
    if style.clip {
        frame.ui_unclip();
        let inner = style.clip_rect(rect);
        frame.ui_clip(rect_min(inner), rect_size(inner));
        true
    } else {
        false
    }
}

fn text_y_centered(frame: &Frame<'_>, style: &UiStyle, rect: Rect) -> i32 {
    let line_h = Frame::font_of(&frame.d.fonts, style.font).line_height().floor() as i32;
    let glyph_h = (line_h - 1).max(1);
    rect.y + ((rect.h - glyph_h) / 2).max(0)
}

fn rich_style(color: Color, style: &UiStyle) -> RichTextStyle {
    let mut rs = RichTextStyle::new().color(color);
    if let Some(outline) = style.outline {
        rs = rs.outline(outline);
    }
    rs
}

fn draw_item_bg(frame: &mut Frame<'_>, rect: Rect, style: &UiStyle, focused: bool, active: bool) {
    let fill = if active {
        style.item_active_bg
    } else if focused {
        style.item_focus_bg
    } else {
        style.item_bg
    };
    if let Some(panel) = style.item_panel {
        let tint = if active || focused { fill } else { style.panel_tint };
        frame.ui_panel(&panel, rect).tint(tint);
    } else {
        draw_rect(frame, rect, fill);
    }
    if focused {
        let bar_w = 2.min(rect.w);
        draw_rect(frame, Rect { x: rect.x, y: rect.y, w: bar_w, h: rect.h }, style.accent);
    }
}

fn draw_heading(frame: &mut Frame<'_>, rect: Rect, style: &UiStyle, text: &str) {
    if rect.w <= 2 || rect.h <= 0 {
        return;
    }
    let y = text_y_centered(frame, style, rect);
    let w = (rect.w - 4).max(1) as f32;
    frame.ui_rich_text_box(
        style.font,
        Vec2::new((rect.x + 2) as f32, y as f32),
        w,
        Align::Left,
        text,
        rich_style(style.text_focus, style),
    );
}

fn draw_hint_row(frame: &mut Frame<'_>, input_override: Option<&Input>, rect: Rect, style: &UiStyle, template: &str) {
    if rect.w <= 2 || rect.h <= 0 {
        return;
    }
    let y = text_y_centered(frame, style, rect);
    let w = (rect.w - 4).max(1) as f32;
    let mut buf = StackStr::<256>::new();
    let resolved = frame.locale().get(template);
    let input = input_override.unwrap_or_else(|| frame.input());
    input.write_hint(resolved, &mut buf);
    frame.ui_rich_text_box(
        style.font,
        Vec2::new((rect.x + 2) as f32, y as f32),
        w,
        Align::Left,
        buf.as_str(),
        rich_style(style.text_muted, style),
    );
}

fn draw_button(
    frame: &mut Frame<'_>,
    rect: Rect,
    style: &UiStyle,
    centered: bool,
    label: &str,
    focused: bool,
) {
    draw_item_bg(frame, rect, style, focused, false);
    if rect.w <= 4 || rect.h <= 0 {
        return;
    }
    let y = text_y_centered(frame, style, rect);
    let (x, w, align) = if centered {
        (rect.x + 2, (rect.w - 4).max(1), Align::Center)
    } else {
        (rect.x + 5, (rect.w - 8).max(1), Align::Left)
    };
    let color = if focused { style.text_focus } else { style.text };
    frame.ui_rich_text_box(style.font, Vec2::new(x as f32, y as f32), w as f32, align, label, rich_style(color, style));
}

fn draw_toggle(frame: &mut Frame<'_>, rect: Rect, style: &UiStyle, label: &str, value: bool, focused: bool) {
    draw_item_bg(frame, rect, style, focused, false);
    let box_r = style.toggle_box_rect(rect);
    let y = text_y_centered(frame, style, rect);
    let label_w = (box_r.x - rect.x - 24).max(8);
    let color = if focused { style.text_focus } else { style.text };
    frame.ui_rich_text_box(
        style.font,
        Vec2::new((rect.x + 5) as f32, y as f32),
        label_w as f32,
        Align::Left,
        label,
        rich_style(color, style),
    );

    // Optional "ON"/"OFF" readout just left of the toggle box when space allows.
    let status_w = 18;
    if box_r.x - (rect.x + 5) > status_w + 16 {
        let status = if value { "ON" } else { "OFF" };
        let sc = if value { style.accent } else { style.text_muted };
        frame.ui_rich_text_box(
            style.font,
            Vec2::new((box_r.x - status_w - 2) as f32, y as f32),
            status_w as f32,
            Align::Right,
            status,
            rich_style(sc, style),
        );
    }

    // Crisp pixel switch box.
    draw_rect(frame, box_r, style.bg);
    draw_border(frame, box_r, 1, if focused { style.accent } else { style.border_color });
    let knob_w = ((box_r.w - 2) / 2).max(2);
    let knob_h = (box_r.h - 2).max(1);
    let knob_x = if value { box_r.x + box_r.w - 1 - knob_w } else { box_r.x + 1 };
    let knob_color = if value { style.accent } else { style.text_muted };
    draw_rect(frame, Rect { x: knob_x, y: box_r.y + 1, w: knob_w, h: knob_h }, knob_color);
}

#[allow(clippy::too_many_arguments)]
fn draw_slider(
    frame: &mut Frame<'_>,
    rect: Rect,
    style: &UiStyle,
    label: &str,
    value: f32,
    min: f32,
    max: f32,
    focused: bool,
    dragging: bool,
) {
    draw_item_bg(frame, rect, style, focused, dragging);
    let track = style.slider_track_rect(rect);
    let val_r = style.slider_value_rect(rect);
    let y = text_y_centered(frame, style, rect);
    let color = if focused { style.text_focus } else { style.text };
    let label_w = (track.x - rect.x - 7).max(4);
    frame.ui_rich_text_box(
        style.font,
        Vec2::new((rect.x + 5) as f32, y as f32),
        label_w as f32,
        Align::Left,
        label,
        rich_style(color, style),
    );

    // Track + filled bar + pixel knob.
    let t = if max > min && value.is_finite() { ((value - min) / (max - min)).clamp(0.0, 1.0) } else { 0.0 };
    draw_rect(frame, track, style.bg);
    draw_border(frame, track, 1, if focused || dragging { style.accent } else { style.border_color });
    let inner_w = (track.w - 2).max(0);
    let fill_w = (t * inner_w as f32).round() as i32;
    if fill_w > 0 && track.h > 2 {
        draw_rect(frame, Rect { x: track.x + 1, y: track.y + 1, w: fill_w, h: track.h - 2 }, style.accent);
    } else if fill_w > 0 {
        draw_rect(frame, Rect { x: track.x, y: track.y, w: fill_w, h: track.h }, style.accent);
    }
    let knob_w = 2.min(track.w);
    let knob_x = (track.x + (t * (track.w - knob_w).max(0) as f32).round() as i32)
        .clamp(track.x, track.x + (track.w - knob_w).max(0));
    draw_rect(
        frame,
        Rect { x: knob_x, y: track.y - 1, w: knob_w, h: track.h + 2 },
        if focused || dragging { style.text_focus } else { style.text },
    );

    // Zero-allocation value readout.
    let mut buf = StackStr::<16>::new();
    if (min - 0.0).abs() < 1e-5 && (max - 1.0).abs() < 1e-5 {
        let _ = write!(buf, "{}%", (t * 100.0).round() as i32);
    } else if value.is_finite() && (value - value.round()).abs() < 1e-4 {
        let _ = write!(buf, "{}", value.round() as i32);
    } else if value.is_finite() {
        let _ = write!(buf, "{:.1}", value);
    }
    if val_r.w > 0 {
        frame.ui_rich_text_box(
            style.font,
            Vec2::new(val_r.x as f32, y as f32),
            val_r.w as f32,
            Align::Right,
            buf.as_str(),
            rich_style(if focused { style.accent } else { style.text_muted }, style),
        );
    }
}

fn draw_choice(
    frame: &mut Frame<'_>,
    rect: Rect,
    style: &UiStyle,
    label: &str,
    options: &[&str],
    selected: usize,
    focused: bool,
) {
    draw_item_bg(frame, rect, style, focused, false);
    let val_r = style.choice_value_rect(rect);
    let y = text_y_centered(frame, style, rect);
    let color = if focused { style.text_focus } else { style.text };
    let label_w = (val_r.x - rect.x - 7).max(4);
    frame.ui_rich_text_box(
        style.font,
        Vec2::new((rect.x + 5) as f32, y as f32),
        label_w as f32,
        Align::Left,
        label,
        rich_style(color, style),
    );
    let opt = options.get(selected).copied().or_else(|| options.first().copied()).unwrap_or("---");
    let mut buf = StackStr::<128>::new();
    let _ = write!(buf, "< {} >", opt);
    if val_r.w > 0 {
        frame.ui_rich_text_box(
            style.font,
            Vec2::new(val_r.x as f32, y as f32),
            val_r.w as f32,
            Align::Right,
            buf.as_str(),
            rich_style(if focused { style.accent } else { style.text }, style),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_list(
    frame: &mut Frame<'_>,
    rect: Rect,
    style: &UiStyle,
    label: &str,
    items: &[&str],
    visible_rows: usize,
    selected: usize,
    scroll: usize,
    focused: bool,
) {
    draw_rect(frame, rect, style.bg);
    draw_border(frame, rect, 1, if focused { style.accent } else { style.border_color });
    let has_label = !label.is_empty();
    let rh = style.effective_row_height();
    if has_label {
        let header_r = Rect { x: rect.x + 1, y: rect.y + 1, w: (rect.w - 2).max(0), h: rh };
        draw_rect(frame, header_r, style.item_bg);
        let hy = text_y_centered(frame, style, header_r);
        frame.ui_rich_text_box(
            style.font,
            Vec2::new((header_r.x + 3) as f32, hy as f32),
            (header_r.w - 6).max(1) as f32,
            Align::Left,
            label,
            rich_style(if focused { style.text_focus } else { style.text_muted }, style),
        );
    }

    let vis = visible_rows.max(1);
    let max_scroll = items.len().saturating_sub(vis);
    let scroll = scroll.min(max_scroll);
    let vp = style.list_viewport_rect(rect, has_label);
    if vp.w > 0 && vp.h > 0 {
        frame.with_ui_clip(rect_min(vp), rect_size(vp), |f| {
            for r in 0..vis {
                let row_idx = scroll + r;
                if row_idx >= items.len() {
                    break;
                }
                let rr = style.list_row_rect(rect, has_label, r);
                let is_sel = row_idx == selected;
                let fill = if is_sel && focused {
                    style.item_focus_bg
                } else if is_sel {
                    style.item_bg
                } else {
                    style.bg
                };
                draw_rect(f, rr, fill);
                if is_sel && focused {
                    draw_rect(f, Rect { x: rr.x, y: rr.y, w: 2.min(rr.w), h: rr.h }, style.accent);
                }
                let ry = text_y_centered(f, style, rr);
                let tc = if is_sel && focused {
                    style.text_focus
                } else if is_sel {
                    style.accent
                } else {
                    style.text
                };
                f.ui_rich_text_box(
                    style.font,
                    Vec2::new((rr.x + 4) as f32, ry as f32),
                    (rr.w - 6).max(1) as f32,
                    Align::Left,
                    items[row_idx],
                    rich_style(tc, style),
                );
            }
        });
    }

    // Scrollbar + clickable up/down indicators when list overflows visible_rows.
    let sb = style.list_scrollbar_rect(rect, has_label);
    if sb.w >= 4 && sb.h >= 6 {
        draw_rect(frame, sb, style.item_bg);
        if items.len() > vis {
            let up_r = style.list_scroll_up_rect(rect, has_label);
            let dn_r = style.list_scroll_down_rect(rect, has_label);
            let up_c = if scroll > 0 { style.accent } else { style.text_muted };
            let dn_c = if scroll < max_scroll { style.accent } else { style.text_muted };
            draw_rect(frame, Rect { x: up_r.x + (up_r.w - 2) / 2, y: up_r.y + 2, w: 2, h: 2 }, up_c);
            draw_rect(frame, Rect { x: dn_r.x + (dn_r.w - 2) / 2, y: dn_r.y + dn_r.h - 4, w: 2, h: 2 }, dn_c);
            // Thumb between arrows.
            let track_y = sb.y + 5;
            let track_h = (sb.h - 10).max(2);
            let thumb_h = ((vis as i32 * track_h) / items.len() as i32).max(3).min(track_h);
            let travel = (track_h - thumb_h).max(0);
            let thumb_y = track_y + if max_scroll > 0 { (scroll as i32 * travel) / max_scroll as i32 } else { 0 };
            draw_rect(frame, Rect { x: sb.x + 2, y: thumb_y, w: (sb.w - 4).max(2), h: thumb_h }, style.accent);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_key_capture(
    frame: &mut Frame<'_>,
    input_override: Option<&Input>,
    rect: Rect,
    style: &UiStyle,
    label: &str,
    action: &str,
    slot: usize,
    focused: bool,
    capturing: bool,
    conflict: Option<&MenuConflict>,
) {
    draw_item_bg(frame, rect, style, focused, capturing || conflict.is_some());
    let y = text_y_centered(frame, style, rect);

    if let Some(conf) = conflict {
        let swap_r = style.conflict_swap_rect(rect);
        let cancel_r = style.conflict_cancel_rect(rect);
        let msg_w = (swap_r.x - rect.x - 6).max(8);
        let mut msg = StackStr::<64>::new();
        let _ = write!(msg, "USED: {}", conf.conflict_action.as_str());
        frame.ui_rich_text_box(
            style.font,
            Vec2::new((rect.x + 5) as f32, y as f32),
            msg_w as f32,
            Align::Left,
            msg.as_str(),
            rich_style(style.danger, style),
        );
        // [SWAP] button
        draw_rect(frame, swap_r, if conf.select_swap { style.accent } else { style.bg });
        draw_border(frame, swap_r, 1, style.accent);
        frame.ui_rich_text_box(
            style.font,
            Vec2::new(swap_r.x as f32, y as f32),
            swap_r.w.max(1) as f32,
            Align::Center,
            "SWAP",
            rich_style(if conf.select_swap { style.bg } else { style.text }, style),
        );
        // [ESC] button
        draw_rect(frame, cancel_r, if !conf.select_swap { style.accent } else { style.bg });
        draw_border(frame, cancel_r, 1, style.border_color);
        frame.ui_rich_text_box(
            style.font,
            Vec2::new(cancel_r.x as f32, y as f32),
            cancel_r.w.max(1) as f32,
            Align::Center,
            "ESC",
            rich_style(if !conf.select_swap { style.bg } else { style.text_muted }, style),
        );
        return;
    }

    let half = (rect.w / 2).max(4);
    let color = if focused { style.text_focus } else { style.text };
    frame.ui_rich_text_box(
        style.font,
        Vec2::new((rect.x + 5) as f32, y as f32),
        (half - 6).max(4) as f32,
        Align::Left,
        label,
        rich_style(color, style),
    );

    let val_x = rect.x + half;
    let val_w = (rect.w - half - 4).max(4);
    if capturing {
        frame.ui_rich_text_box(
            style.font,
            Vec2::new(val_x as f32, y as f32),
            val_w as f32,
            Align::Right,
            "PRESS INPUT...",
            rich_style(style.accent, style),
        );
    } else {
        let mut buf = StackStr::<64>::new();
        let input = input_override.unwrap_or_else(|| frame.input());
        if let Some(btn) = input.binding_slot(action, slot) {
            input.write_button_hint(btn, &mut buf);
        } else {
            let _ = buf.write_str("---");
        }
        frame.ui_rich_text_box(
            style.font,
            Vec2::new(val_x as f32, y as f32),
            val_w as f32,
            Align::Right,
            buf.as_str(),
            rich_style(if focused { style.accent } else { style.text_muted }, style),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text_field(
    frame: &mut Frame<'_>,
    input_override: Option<&Input>,
    rect: Rect,
    style: &UiStyle,
    label: &str,
    field: &TextField,
    focused: bool,
    editing: bool,
) {
    draw_item_bg(frame, rect, style, focused, editing);
    let box_r = style.text_box_rect(rect);
    let y = text_y_centered(frame, style, rect);
    let color = if focused { style.text_focus } else { style.text };
    let label_w = (box_r.x - rect.x - 7).max(4);
    frame.ui_rich_text_box(
        style.font,
        Vec2::new((rect.x + 5) as f32, y as f32),
        label_w as f32,
        Align::Left,
        label,
        rich_style(color, style),
    );

    draw_rect(frame, box_r, style.bg);
    draw_border(frame, box_r, 1, if editing { style.accent } else if focused { style.text } else { style.border_color });

    let inner = Rect {
        x: box_r.x + 2,
        y: box_r.y + 1,
        w: (box_r.w - 4).max(0),
        h: (box_r.h - 2).max(0),
    };
    if inner.w <= 0 || inner.h <= 0 {
        return;
    }

    let (before_w, comp_w, glyph_h) = {
        let font = Frame::font_of(&frame.d.fonts, style.font);
        let bw = font.width(field.before_cursor()).floor() as i32;
        let input = input_override.unwrap_or_else(|| frame.input());
        let cw = if editing {
            input.composing().map_or(0, |(s, _)| font.width(s).floor() as i32)
        } else {
            0
        };
        let gh = (font.line_height().floor() as i32 - 1).max(1);
        (bw, cw, gh)
    };
    let scroll_x = (before_w + comp_w + 3 - inner.w).max(0);
    let text_y = inner.y + ((inner.h - glyph_h) / 2).max(0);
    let text_color = if editing || focused { style.text_focus } else { style.text };

    // Copy composing string onto the stack so we do not hold an immutable borrow of `frame`.
    let mut comp_buf = StackStr::<128>::new();
    let has_comp = if editing {
        let input = input_override.unwrap_or_else(|| frame.input());
        if let Some((preedit, _)) = input.composing() {
            let _ = comp_buf.write_str(preedit);
            !comp_buf.as_str().is_empty()
        } else {
            false
        }
    } else {
        false
    };

    frame.with_ui_clip(rect_min(inner), rect_size(inner), |f| {
        let base_x = inner.x - scroll_x;
        let before = field.before_cursor();
        if !before.is_empty() {
            f.ui_text_in(style.font, Vec2::new(base_x as f32, text_y as f32), before).tint(text_color);
        }
        let mut cursor_x = base_x + before_w;
        if has_comp {
            f.ui_text_in(style.font, Vec2::new(cursor_x as f32, text_y as f32), comp_buf.as_str()).tint(style.accent);
            draw_rect(f, Rect { x: cursor_x, y: text_y + glyph_h, w: comp_w.max(2), h: 1 }, style.accent);
            cursor_x += comp_w;
        }
        let after = field.after_cursor();
        if !after.is_empty() {
            f.ui_text_in(style.font, Vec2::new(cursor_x as f32, text_y as f32), after).tint(text_color);
        }
        if editing && !has_comp {
            draw_rect(f, Rect { x: cursor_x, y: inner.y, w: 1, h: inner.h.max(1) }, style.accent);
        }
    });
}

/// Read-only **Menu Kit** draw scope returned by [`Frame::menu_column`] / [`Frame::menu_row`].
///
/// Designed for `Game::draw(&self, frame: &mut Frame)`: borrows `&MenuState` immutably, matches
/// the exact integer pixel geometry of `Menu`, and automatically balances hardware **UI Clip**
/// on drop.
pub struct FrameMenu<'f, 'a> {
    frame: &'f mut Frame<'a>,
    state: &'f MenuState,
    cursor: MenuCursor,
    next_item: usize,
    clipped: bool,
}

impl<'f, 'a> FrameMenu<'f, 'a> {
    fn new(frame: &'f mut Frame<'a>, rect: Rect, direction: MenuDirection, style: &UiStyle, state: &'f MenuState) -> Self {
        let clipped = begin_container(frame, rect, style);
        FrameMenu {
            frame,
            state,
            cursor: MenuCursor::new(rect, direction, *style),
            next_item: 0,
            clipped,
        }
    }

    /// Draws a non-focusable heading or **Rich Text** label row.
    pub fn heading(&mut self, text: &str) {
        let r = self.cursor.next_row_rect();
        draw_heading(self.frame, r, &self.cursor.style, text);
    }

    /// Draws a non-focusable inline button-hint row formatted against `frame.input()`.
    pub fn hint(&mut self, template: &str) {
        let r = self.cursor.next_row_rect();
        draw_hint_row(self.frame, None, r, &self.cursor.style, template);
    }

    /// Draws a non-focusable pixel separator line.
    pub fn separator(&mut self) {
        let r = self.cursor.next_separator_rect();
        draw_rect(self.frame, r, self.cursor.style.border_color);
    }

    /// Draws a focusable push button.
    pub fn button(&mut self, label: &str) {
        let idx = self.next_item;
        self.next_item += 1;
        let r = self.cursor.next_row_rect();
        let centered = self.cursor.direction == MenuDirection::Row || self.cursor.sub_row.is_some();
        draw_button(self.frame, r, &self.cursor.style, centered, label, self.state.focus() == idx);
    }

    /// Draws a focusable boolean toggle row.
    pub fn toggle(&mut self, label: &str, value: bool) {
        let idx = self.next_item;
        self.next_item += 1;
        let r = self.cursor.next_row_rect();
        draw_toggle(self.frame, r, &self.cursor.style, label, value, self.state.focus() == idx);
    }

    /// Draws a focusable stepped slider row.
    pub fn slider(&mut self, label: &str, value: f32, min: f32, max: f32) {
        let idx = self.next_item;
        self.next_item += 1;
        let r = self.cursor.next_row_rect();
        let focused = self.state.focus() == idx;
        let dragging = self.state.active_slider() == Some(idx);
        draw_slider(self.frame, r, &self.cursor.style, label, value, min, max, focused, dragging);
    }

    /// Draws a focusable multi-option choice row.
    pub fn choice(&mut self, label: &str, options: &[&str], selected: usize) {
        let idx = self.next_item;
        self.next_item += 1;
        let r = self.cursor.next_row_rect();
        draw_choice(self.frame, r, &self.cursor.style, label, options, selected, self.state.focus() == idx);
    }

    /// Draws a focusable scrollable list clipped to `visible_rows`.
    pub fn list(&mut self, label: &str, items: &[&str], visible_rows: usize, selected: usize) {
        let idx = self.next_item;
        self.next_item += 1;
        let h = self.cursor.style.list_height(!label.is_empty(), visible_rows);
        let r = self.cursor.next_rect(h);
        let scroll = self.state.list_scroll(idx);
        draw_list(self.frame, r, &self.cursor.style, label, items, visible_rows, selected, scroll, self.state.focus() == idx);
    }

    /// Draws a focusable key-capture row showing the current inline button hint, capture prompt,
    /// or conflict resolution buttons (`SWAP` / `ESC`).
    pub fn key_capture(&mut self, label: &str, action: &str, slot: usize) {
        let idx = self.next_item;
        self.next_item += 1;
        let r = self.cursor.next_row_rect();
        let focused = self.state.focus() == idx;
        let capturing = self.state.capturing_row() == Some(idx);
        let conflict = self.state.conflict().filter(|c| c.item == idx);
        draw_key_capture(self.frame, None, r, &self.cursor.style, label, action, slot, focused, capturing, conflict);
    }

    /// Draws a focusable single-line Unicode text input integrated with [`TextField`] and live
    /// IME `frame.input().composing()`.
    pub fn text_field(&mut self, label: &str, field: &TextField) {
        let idx = self.next_item;
        self.next_item += 1;
        let r = self.cursor.next_row_rect();
        let focused = self.state.focus() == idx;
        let editing = self.state.editing_text() == Some(idx);
        draw_text_field(self.frame, None, r, &self.cursor.style, label, field, focused, editing);
    }

    /// Lays out `count` sibling controls horizontally within one row of a column menu.
    pub fn inline_row<R>(&mut self, count: usize, f: impl FnOnce(&mut FrameMenu<'f, 'a>) -> R) -> R {
        let saved = self.cursor.begin_sub_row(count);
        let r = f(self);
        self.cursor.end_sub_row(saved);
        r
    }
}

impl Drop for FrameMenu<'_, '_> {
    fn drop(&mut self) {
        if self.clipped {
            self.frame.ui_unclip();
        }
    }
}

/// Single-pass immediate-mode **Menu Kit** scope on [`Frame`] that reads `frame.input()` to
/// both drive interaction and draw controls in one call (`Frame::menu_column_mut` / `menu_row_mut`).
pub struct InteractiveMenu<'f, 'a> {
    frame: &'f mut Frame<'a>,
    core: MenuCore<'f>,
    clipped: bool,
}

impl<'f, 'a> InteractiveMenu<'f, 'a> {
    fn new(frame: &'f mut Frame<'a>, rect: Rect, direction: MenuDirection, style: &UiStyle, state: &'f mut MenuState) -> Self {
        let clipped = begin_container(frame, rect, style);
        let input = frame.input();
        let core = MenuCore::begin(rect, direction, *style, state, input);
        InteractiveMenu { frame, core, clipped }
    }

    pub fn heading(&mut self, text: &str) {
        let r = self.core.heading_rect();
        draw_heading(self.frame, r, self.core.style(), text);
    }

    pub fn hint(&mut self, template: &str) {
        let r = self.core.heading_rect();
        draw_hint_row(self.frame, None, r, self.core.style(), template);
    }

    pub fn separator(&mut self) {
        let r = self.core.separator_rect();
        draw_rect(self.frame, r, self.core.style().border_color);
    }

    pub fn button(&mut self, label: &str) -> bool {
        let (idx, r, activated) = self.core.button();
        let centered = self.core.cursor.direction == MenuDirection::Row || self.core.cursor.sub_row.is_some();
        draw_button(self.frame, r, self.core.style(), centered, label, self.core.state.focus() == idx);
        activated
    }

    pub fn toggle(&mut self, label: &str, value: &mut bool) -> bool {
        let (idx, r, changed) = self.core.toggle(value);
        draw_toggle(self.frame, r, self.core.style(), label, *value, self.core.state.focus() == idx);
        changed
    }

    pub fn slider(&mut self, label: &str, value: &mut f32, min: f32, max: f32, step: f32) -> bool {
        let (idx, r, changed) = self.core.slider(value, min, max, step);
        let focused = self.core.state.focus() == idx;
        let dragging = self.core.state.active_slider() == Some(idx);
        draw_slider(self.frame, r, self.core.style(), label, *value, min, max, focused, dragging);
        changed
    }

    pub fn choice(&mut self, label: &str, options: &[&str], selected: &mut usize) -> bool {
        let (idx, r, changed) = self.core.choice(options.len(), selected);
        draw_choice(self.frame, r, self.core.style(), label, options, *selected, self.core.state.focus() == idx);
        changed
    }

    pub fn list(&mut self, label: &str, items: &[&str], visible_rows: usize, selected: &mut usize) -> ListResult {
        let (idx, r, res) = self.core.list(!label.is_empty(), items.len(), visible_rows, selected);
        let scroll = self.core.state.list_scroll(idx);
        draw_list(self.frame, r, self.core.style(), label, items, visible_rows, *selected, scroll, self.core.state.focus() == idx);
        res
    }

    pub fn text_field(&mut self, label: &str, field: &mut TextField) -> TextFieldResult {
        let input = self.frame.input();
        let (idx, r, res) = self.core.text_field(field, input);
        let focused = self.core.state.focus() == idx;
        let editing = self.core.state.editing_text() == Some(idx);
        draw_text_field(self.frame, None, r, self.core.style(), label, field, focused, editing);
        res
    }

    pub fn inline_row<R>(&mut self, count: usize, f: impl FnOnce(&mut InteractiveMenu<'f, 'a>) -> R) -> R {
        let saved = self.core.begin_sub_row(count);
        let r = f(self);
        self.core.end_sub_row(saved);
        r
    }

    pub fn back_pressed(&self) -> bool {
        self.core.nav.back && !self.core.back_consumed
    }
}

impl Drop for InteractiveMenu<'_, '_> {
    fn drop(&mut self) {
        self.core.finish();
        if self.clipped {
            self.frame.ui_unclip();
        }
    }
}

/// Single-pass immediate-mode **Menu Kit** scope on [`Frame`] borrowing `&mut Input` so all 7
/// controls—including `key_capture` (`capture`, `rebind`, `swap_rebind`)—interact and render
/// in one pass (`Frame::menu_column_with_input` / `menu_row_with_input`).
pub struct InteractiveMenuMut<'f, 'a> {
    frame: &'f mut Frame<'a>,
    core: MenuCore<'f>,
    input: &'f mut Input,
    clipped: bool,
}

impl<'f, 'a> InteractiveMenuMut<'f, 'a> {
    fn new(
        frame: &'f mut Frame<'a>,
        rect: Rect,
        direction: MenuDirection,
        style: &UiStyle,
        state: &'f mut MenuState,
        input: &'f mut Input,
    ) -> Self {
        let clipped = begin_container(frame, rect, style);
        let core = MenuCore::begin(rect, direction, *style, state, input);
        InteractiveMenuMut { frame, core, input, clipped }
    }

    pub fn heading(&mut self, text: &str) {
        let r = self.core.heading_rect();
        draw_heading(self.frame, r, self.core.style(), text);
    }

    pub fn hint(&mut self, template: &str) {
        let r = self.core.heading_rect();
        draw_hint_row(self.frame, Some(self.input), r, self.core.style(), template);
    }

    pub fn separator(&mut self) {
        let r = self.core.separator_rect();
        draw_rect(self.frame, r, self.core.style().border_color);
    }

    pub fn button(&mut self, label: &str) -> bool {
        let (idx, r, activated) = self.core.button();
        let centered = self.core.cursor.direction == MenuDirection::Row || self.core.cursor.sub_row.is_some();
        draw_button(self.frame, r, self.core.style(), centered, label, self.core.state.focus() == idx);
        activated
    }

    pub fn toggle(&mut self, label: &str, value: &mut bool) -> bool {
        let (idx, r, changed) = self.core.toggle(value);
        draw_toggle(self.frame, r, self.core.style(), label, *value, self.core.state.focus() == idx);
        changed
    }

    pub fn slider(&mut self, label: &str, value: &mut f32, min: f32, max: f32, step: f32) -> bool {
        let (idx, r, changed) = self.core.slider(value, min, max, step);
        let focused = self.core.state.focus() == idx;
        let dragging = self.core.state.active_slider() == Some(idx);
        draw_slider(self.frame, r, self.core.style(), label, *value, min, max, focused, dragging);
        changed
    }

    pub fn choice(&mut self, label: &str, options: &[&str], selected: &mut usize) -> bool {
        let (idx, r, changed) = self.core.choice(options.len(), selected);
        draw_choice(self.frame, r, self.core.style(), label, options, *selected, self.core.state.focus() == idx);
        changed
    }

    pub fn list(&mut self, label: &str, items: &[&str], visible_rows: usize, selected: &mut usize) -> ListResult {
        let (idx, r, res) = self.core.list(!label.is_empty(), items.len(), visible_rows, selected);
        let scroll = self.core.state.list_scroll(idx);
        draw_list(self.frame, r, self.core.style(), label, items, visible_rows, *selected, scroll, self.core.state.focus() == idx);
        res
    }

    pub fn key_capture(&mut self, label: &str, action: &str, slot: usize) -> KeyCaptureOutcome {
        let (idx, r, outcome) = self.core.key_capture(action, slot, self.input);
        let focused = self.core.state.focus() == idx;
        let capturing = self.core.state.capturing_row() == Some(idx);
        let conflict = self.core.state.conflict().copied().filter(|c| c.item == idx);
        let style = *self.core.style();
        draw_key_capture(self.frame, Some(self.input), r, &style, label, action, slot, focused, capturing, conflict.as_ref());
        outcome
    }

    pub fn text_field(&mut self, label: &str, field: &mut TextField) -> TextFieldResult {
        let (idx, r, res) = self.core.text_field(field, self.input);
        let focused = self.core.state.focus() == idx;
        let editing = self.core.state.editing_text() == Some(idx);
        draw_text_field(self.frame, Some(self.input), r, self.core.style(), label, field, focused, editing);
        res
    }

    pub fn inline_row<R>(&mut self, count: usize, f: impl FnOnce(&mut InteractiveMenuMut<'f, 'a>) -> R) -> R {
        let saved = self.core.begin_sub_row(count);
        let r = f(self);
        self.core.end_sub_row(saved);
        r
    }

    pub fn back_pressed(&self) -> bool {
        self.core.nav.back && !self.core.back_consumed
    }
}

impl Drop for InteractiveMenuMut<'_, '_> {
    fn drop(&mut self) {
        self.core.finish();
        if self.clipped {
            self.frame.ui_unclip();
        }
    }
}

impl<'a> Frame<'a> {
    /// Begins drawing an immediate-mode column **Menu Kit** stack inside `rect` using `style`
    /// and read-only `state` (ideal for `Game::draw(&self, frame: &mut Frame)`).
    pub fn menu_column<'f>(&'f mut self, rect: Rect, style: &UiStyle, state: &'f MenuState) -> FrameMenu<'f, 'a> {
        FrameMenu::new(self, rect, MenuDirection::Column, style, state)
    }

    /// Begins drawing an immediate-mode horizontal row **Menu Kit** stack inside `rect`.
    pub fn menu_row<'f>(&'f mut self, rect: Rect, style: &UiStyle, state: &'f MenuState) -> FrameMenu<'f, 'a> {
        FrameMenu::new(self, rect, MenuDirection::Row, style, state)
    }

    /// Begins drawing an immediate-mode **Menu Kit** stack in `direction` inside `rect`.
    pub fn menu<'f>(&'f mut self, rect: Rect, direction: MenuDirection, style: &UiStyle, state: &'f MenuState) -> FrameMenu<'f, 'a> {
        FrameMenu::new(self, rect, direction, style, state)
    }

    /// Single-pass immediate-mode column **Menu Kit** on `Frame` that both interacts (reading
    /// `self.input()`) and renders controls in one call.
    pub fn menu_column_mut<'f>(&'f mut self, rect: Rect, style: &UiStyle, state: &'f mut MenuState) -> InteractiveMenu<'f, 'a> {
        InteractiveMenu::new(self, rect, MenuDirection::Column, style, state)
    }

    /// Single-pass immediate-mode horizontal row **Menu Kit** on `Frame`.
    pub fn menu_row_mut<'f>(&'f mut self, rect: Rect, style: &UiStyle, state: &'f mut MenuState) -> InteractiveMenu<'f, 'a> {
        InteractiveMenu::new(self, rect, MenuDirection::Row, style, state)
    }

    /// Single-pass immediate-mode **Menu Kit** on `Frame` in `direction`.
    pub fn menu_mut<'f>(&'f mut self, rect: Rect, direction: MenuDirection, style: &UiStyle, state: &'f mut MenuState) -> InteractiveMenu<'f, 'a> {
        InteractiveMenu::new(self, rect, direction, style, state)
    }

    /// Single-pass immediate-mode column **Menu Kit** on `Frame` with `&mut Input`, supporting
    /// all 7 controls including `key_capture` in one call.
    pub fn menu_column_with_input<'f>(
        &'f mut self,
        rect: Rect,
        style: &UiStyle,
        state: &'f mut MenuState,
        input: &'f mut Input,
    ) -> InteractiveMenuMut<'f, 'a> {
        InteractiveMenuMut::new(self, rect, MenuDirection::Column, style, state, input)
    }

    /// Single-pass immediate-mode horizontal row **Menu Kit** on `Frame` with `&mut Input`.
    pub fn menu_row_with_input<'f>(
        &'f mut self,
        rect: Rect,
        style: &UiStyle,
        state: &'f mut MenuState,
        input: &'f mut Input,
    ) -> InteractiveMenuMut<'f, 'a> {
        InteractiveMenuMut::new(self, rect, MenuDirection::Row, style, state, input)
    }
}
