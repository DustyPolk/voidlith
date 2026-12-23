//! Zero-allocation **Rich Text** inline-markup parser, layout, and renderer.
//!
//! Supports nested colour tinting (`{color:#rrggbb}` / `{c:#rrggbb}`), per-glyph whole-pixel wave
//! (`{wave}` / `{wave:amp,freq,speed}`) and deterministic tick-locked shake (`{shake}` / `{shake:amp}`),
//! inline atlas sprite icons (`{icon:name}`), closing tags (`{/}`, `{/color}`, `{/c}`, `{/wave}`, `{/shake}`),
//! escaped braces (`{{`, `}}`), and full-text word wrapping prior to typewriter `.reveal(n)` slicing.

use super::atlas::Sprite;
use super::font::{Align, Font};
use super::frame::{FxEntry, OUTLINE, SpriteInstance, UNLIT};
use voidlith_sim::color::Color;
use voidlith_sim::input::{ButtonIconSlot, ButtonIconTag, Key, MouseButton, PadFamily, PadIcon, parse_button_icon_tag};
use glam::Vec2;

/// Maximum number of inline text icons registered on a `Renderer`.
pub const MAX_TEXT_ICONS: usize = 64;

/// Maximum UTF-8 byte length of an inline text icon name.
const MAX_ICON_NAME_BYTES: usize = 32;

/// Maximum nesting depth for each inline style stack (colour, wave, shake).
const MAX_STYLE_DEPTH: usize = 8;

/// Default `{wave}` parameters: amplitude in pixels, phase per glyph, radians per second.
const DEFAULT_WAVE: WaveParams = WaveParams { amp: 1.5, freq: 0.6, speed: 6.0 };

/// Default `{shake}` amplitude in pixels.
const DEFAULT_SHAKE_AMP: f32 = 1.0;

/// Style and typewriter controls for `Frame::rich_text_box` and `Frame::ui_rich_text_box`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RichTextStyle {
    /// Base colour for text outside `{color:...}` tags (default `Color::WHITE`).
    pub color: Color,
    /// Optional 1 px outer outline colour applied to glyphs and inline icons (default `None`).
    pub outline: Option<Color>,
    /// World draw layer for `Frame::rich_text_box` (default `0`; ignored on the overlay).
    pub layer: u8,
    /// When `true`, world glyphs and icons ignore lighting (default `false`; overlay is always unlit).
    pub unlit: bool,
    /// Typewriter character limit (`None` shows all characters). Wrapping always runs on the full text first.
    pub reveal: Option<usize>,
    /// Multiplier on `{wave}` vertical amplitude (default `1.0`; `0.0` disables wave motion).
    pub wave_scale: f32,
    /// Multiplier on `{shake}` jitter amplitude (default `1.0`; `0.0` disables shake motion).
    pub shake_scale: f32,
    /// Opacity of every glyph and inline icon, 0 to 255 (default `255`). Below 255 they are dithered, as `SpriteBuilder::opacity` does (blended on the overlay with `pixel_snap` off and no outline).
    pub opacity: u8,
}

impl Default for RichTextStyle {
    fn default() -> Self {
        RichTextStyle::new()
    }
}

impl RichTextStyle {
    /// Creates a default `RichTextStyle` (white, no outline, layer 0, lit, full reveal, 1.0 motion scales).
    pub const fn new() -> Self {
        RichTextStyle {
            color: Color::WHITE,
            outline: None,
            layer: 0,
            unlit: false,
            reveal: None,
            wave_scale: 1.0,
            shake_scale: 1.0,
            opacity: 255,
        }
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    pub fn outline(mut self, color: Color) -> Self {
        self.outline = Some(color);
        self
    }

    pub fn layer(mut self, layer: u8) -> Self {
        self.layer = layer;
        self
    }

    pub fn unlit(mut self) -> Self {
        self.unlit = true;
        self
    }

    pub fn reveal(mut self, count: usize) -> Self {
        self.reveal = Some(count);
        self
    }

    pub fn wave_scale(mut self, scale: f32) -> Self {
        self.wave_scale = scale;
        self
    }

    pub fn shake_scale(mut self, scale: f32) -> Self {
        self.shake_scale = scale;
        self
    }

    /// 0..1, mapped as `SpriteBuilder::opacity` maps it. Below 1 the text is dithered, except on the overlay with `pixel_snap` off and no outline, where it is blended.
    pub fn opacity(mut self, a: f32) -> Self {
        self.opacity = (a.clamp(0.0, 1.0) * 255.0) as u8;
        self
    }
}

/// CPU layout measurements returned by `Renderer::measure_rich_text`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RichTextMetrics {
    /// Bounding box width (widest wrapped line) and height (`lines * font.line_height()`) in pixels.
    pub size: Vec2,
    /// Total visible characters (markup tags stripped; each registered `{icon:name}` counts as 1; `\n` excluded).
    pub visible_chars: usize,
    /// Number of wrapped lines.
    pub lines: u32,
}

/// One fixed-size inline icon registration (no heap allocation).
#[derive(Copy, Clone, Debug)]
pub(crate) struct IconEntry {
    name: [u8; MAX_ICON_NAME_BYTES],
    name_len: u8,
    pub sprite: Sprite,
    pub width: u16,
    pub height: u16,
    pub pivot: (i16, i16),
}

impl IconEntry {
    const EMPTY: IconEntry = IconEntry {
        name: [0; MAX_ICON_NAME_BYTES],
        name_len: 0,
        sprite: Sprite::WHITE,
        width: 0,
        height: 0,
        pivot: (0, 0),
    };

    fn matches(&self, query: &str) -> bool {
        let len = self.name_len as usize;
        len == query.len() && &self.name[..len] == query.as_bytes()
    }
}

/// Compact fixed-size sprite descriptor for registered button icons (no name buffer needed).
#[derive(Copy, Clone, Debug)]
pub(crate) struct SpriteIcon {
    sprite: Sprite,
    width: u16,
    height: u16,
    pivot: (i16, i16),
}

impl SpriteIcon {
    const EMPTY: SpriteIcon = SpriteIcon {
        sprite: Sprite::WHITE,
        width: 0,
        height: 0,
        pivot: (0, 0),
    };

    fn to_entry(self) -> Option<IconEntry> {
        (self.width > 0).then_some(IconEntry {
            name: [0; MAX_ICON_NAME_BYTES],
            name_len: 0,
            sprite: self.sprite,
            width: self.width,
            height: self.height,
            pivot: self.pivot,
        })
    }
}

/// Direct-indexed button-icon table covering all 4 pad families, 63 keyboard keys, and 3 mouse
/// buttons without consuming any of the `MAX_TEXT_ICONS` (64) custom icon slots.
#[derive(Copy, Clone, Debug)]
pub(crate) struct ButtonIcons {
    pad: [[SpriteIcon; PadIcon::COUNT]; 4],
    keys: [SpriteIcon; Key::COUNT],
    mouse: [SpriteIcon; 3],
}

impl ButtonIcons {
    pub(crate) const fn new() -> Self {
        ButtonIcons {
            pad: [[SpriteIcon::EMPTY; PadIcon::COUNT]; 4],
            keys: [SpriteIcon::EMPTY; Key::COUNT],
            mouse: [SpriteIcon::EMPTY; 3],
        }
    }

    pub(crate) fn set(&mut self, slot: ButtonIconSlot, sprite: Sprite, size: (u32, u32), pivot: (i32, i32)) {
        let icon = SpriteIcon {
            sprite,
            width: size.0.min(u16::MAX as u32) as u16,
            height: size.1.min(u16::MAX as u32) as u16,
            pivot: (
                pivot.0.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
                pivot.1.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            ),
        };
        match slot {
            ButtonIconSlot::Pad(family, pad_icon) => self.pad[family as usize][pad_icon as usize] = icon,
            ButtonIconSlot::Key(key) => self.keys[key as usize] = icon,
            ButtonIconSlot::Mouse(btn) => self.mouse[btn as usize - MouseButton::Left as usize] = icon,
        }
    }

    fn get(&self, slot: ButtonIconSlot) -> Option<IconEntry> {
        match slot {
            ButtonIconSlot::Pad(family, pad_icon) => self.pad[family as usize][pad_icon as usize].to_entry(),
            ButtonIconSlot::Key(key) => self.keys[key as usize].to_entry(),
            ButtonIconSlot::Mouse(btn) => self.mouse[btn as usize - MouseButton::Left as usize].to_entry(),
        }
    }

    fn find(&self, name: &str) -> Option<IconEntry> {
        match parse_button_icon_tag(name)? {
            ButtonIconTag::Slot(slot) => self.get(slot),
            ButtonIconTag::SharedPad(icon) => self.get(ButtonIconSlot::Pad(PadFamily::Xbox, icon)),
        }
    }
}

/// Fixed-capacity table of inline sprite icons stored directly inside `FrameData`.
#[derive(Copy, Clone, Debug)]
pub(crate) struct TextIcons {
    entries: [IconEntry; MAX_TEXT_ICONS],
    len: usize,
    buttons: ButtonIcons,
}

impl TextIcons {
    pub(crate) const fn new() -> Self {
        TextIcons {
            entries: [IconEntry::EMPTY; MAX_TEXT_ICONS],
            len: 0,
            buttons: ButtonIcons::new(),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.len = 0;
    }

    pub(crate) fn set_button_icons(&mut self, buttons: ButtonIcons) {
        self.buttons = buttons;
    }

    pub(crate) fn clear_button_icons(&mut self) {
        self.buttons = ButtonIcons::new();
    }

    pub(crate) fn register(&mut self, name: &str, sprite: Sprite, size: (u32, u32), pivot: (i32, i32)) -> Result<(), String> {
        if name.is_empty() {
            return Err("text icon name must not be empty".into());
        }
        if name.len() > MAX_ICON_NAME_BYTES {
            return Err(format!("text icon name {name:?} is {} bytes, at most {MAX_ICON_NAME_BYTES}", name.len()));
        }
        let width = size.0.min(u16::MAX as u32) as u16;
        let height = size.1.min(u16::MAX as u32) as u16;
        let pivot = (pivot.0.clamp(i16::MIN as i32, i16::MAX as i32) as i16, pivot.1.clamp(i16::MIN as i32, i16::MAX as i32) as i16);
        for entry in &mut self.entries[..self.len] {
            if entry.matches(name) {
                entry.sprite = sprite;
                entry.width = width;
                entry.height = height;
                entry.pivot = pivot;
                return Ok(());
            }
        }
        if self.len >= MAX_TEXT_ICONS {
            return Err(format!("all {MAX_TEXT_ICONS} text icon slots are taken"));
        }
        let mut buf = [0u8; MAX_ICON_NAME_BYTES];
        buf[..name.len()].copy_from_slice(name.as_bytes());
        self.entries[self.len] = IconEntry {
            name: buf,
            name_len: name.len() as u8,
            sprite,
            width,
            height,
            pivot,
        };
        self.len += 1;
        Ok(())
    }

    pub(crate) fn find(&self, name: &str) -> Option<IconEntry> {
        if name.is_empty() || name.len() > MAX_ICON_NAME_BYTES {
            return None;
        }
        self.entries[..self.len]
            .iter()
            .find(|e| e.matches(name))
            .copied()
            .or_else(|| self.buttons.find(name))
    }
}

#[derive(Copy, Clone, Debug)]
struct WaveParams {
    amp: f32,
    freq: f32,
    speed: f32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum TagKind {
    Color,
    Wave,
    Shake,
}

#[derive(Copy, Clone, Debug)]
enum TagOp {
    PushColor(Color),
    PushWave(WaveParams),
    PushShake(f32),
    PopAny,
    Pop(TagKind),
}

#[derive(Copy, Clone, Debug)]
enum Token {
    Char(char),
    Icon(IconEntry),
    Tag(TagOp),
}

/// Fixed-capacity nested style stack for colour, wave, and shake tags (zero heap allocations).
struct StyleStack {
    base_color: Color,
    colors: [Color; MAX_STYLE_DEPTH],
    color_len: usize,
    waves: [WaveParams; MAX_STYLE_DEPTH],
    wave_len: usize,
    shakes: [f32; MAX_STYLE_DEPTH],
    shake_len: usize,
    order: [TagKind; MAX_STYLE_DEPTH * 3],
    order_len: usize,
}

impl StyleStack {
    fn new(base_color: Color) -> Self {
        StyleStack {
            base_color,
            colors: [Color::WHITE; MAX_STYLE_DEPTH],
            color_len: 0,
            waves: [DEFAULT_WAVE; MAX_STYLE_DEPTH],
            wave_len: 0,
            shakes: [DEFAULT_SHAKE_AMP; MAX_STYLE_DEPTH],
            shake_len: 0,
            order: [TagKind::Color; MAX_STYLE_DEPTH * 3],
            order_len: 0,
        }
    }

    fn apply(&mut self, op: TagOp) {
        match op {
            TagOp::PushColor(c) => {
                if self.color_len < MAX_STYLE_DEPTH {
                    self.colors[self.color_len] = c;
                    self.color_len += 1;
                    self.push_order(TagKind::Color);
                }
            }
            TagOp::PushWave(w) => {
                if self.wave_len < MAX_STYLE_DEPTH {
                    self.waves[self.wave_len] = w;
                    self.wave_len += 1;
                    self.push_order(TagKind::Wave);
                }
            }
            TagOp::PushShake(amp) => {
                if self.shake_len < MAX_STYLE_DEPTH {
                    self.shakes[self.shake_len] = amp;
                    self.shake_len += 1;
                    self.push_order(TagKind::Shake);
                }
            }
            TagOp::PopAny => {
                if self.order_len > 0 {
                    self.order_len -= 1;
                    match self.order[self.order_len] {
                        TagKind::Color => self.color_len = self.color_len.saturating_sub(1),
                        TagKind::Wave => self.wave_len = self.wave_len.saturating_sub(1),
                        TagKind::Shake => self.shake_len = self.shake_len.saturating_sub(1),
                    }
                }
            }
            TagOp::Pop(kind) => {
                let popped = match kind {
                    TagKind::Color if self.color_len > 0 => {
                        self.color_len -= 1;
                        true
                    }
                    TagKind::Wave if self.wave_len > 0 => {
                        self.wave_len -= 1;
                        true
                    }
                    TagKind::Shake if self.shake_len > 0 => {
                        self.shake_len -= 1;
                        true
                    }
                    _ => false,
                };
                if popped && let Some(pos) = self.order[..self.order_len].iter().rposition(|&k| k == kind) {
                    for i in pos..self.order_len - 1 {
                        self.order[i] = self.order[i + 1];
                    }
                    self.order_len -= 1;
                }
            }
        }
    }

    fn push_order(&mut self, kind: TagKind) {
        if self.order_len < self.order.len() {
            self.order[self.order_len] = kind;
            self.order_len += 1;
        }
    }

    fn color(&self) -> Color {
        if self.color_len > 0 { self.colors[self.color_len - 1] } else { self.base_color }
    }

    fn wave(&self) -> Option<WaveParams> {
        (self.wave_len > 0).then(|| self.waves[self.wave_len - 1])
    }

    fn shake(&self) -> Option<f32> {
        (self.shake_len > 0).then(|| self.shakes[self.shake_len - 1])
    }
}

/// Finds the closing `}` for a tag starting after `{`, stopping if `{` or `\n` is hit first.
fn find_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'}' => return Some(i),
            b'{' | b'\n' => return None,
            _ => i += 1,
        }
    }
    None
}

fn parse_hex_color(s: &str) -> Option<Color> {
    let b = s.as_bytes();
    if b.len() != 7 || b[0] != b'#' {
        return None;
    }
    let hex = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    let byte = |hi: u8, lo: u8| Some((hex(hi)? << 4) | hex(lo)?);
    Some(Color::rgb8(byte(b[1], b[2])?, byte(b[3], b[4])?, byte(b[5], b[6])?))
}

fn parse_wave_params(args: &str) -> Option<WaveParams> {
    let mut parts = args.split(',');
    let first = parts.next()?.trim();
    if first.is_empty() {
        return None;
    }
    let a = first.parse::<f32>().ok()?;
    let amp = if a.is_finite() { a } else { DEFAULT_WAVE.amp };
    let mut freq = DEFAULT_WAVE.freq;
    let mut speed = DEFAULT_WAVE.speed;
    if let Some(p2) = parts.next() {
        let p2 = p2.trim();
        if p2.is_empty() {
            return None;
        }
        let f = p2.parse::<f32>().ok()?;
        if f.is_finite() {
            freq = f;
        }
    }
    if let Some(p3) = parts.next() {
        let p3 = p3.trim();
        if p3.is_empty() {
            return None;
        }
        let s = p3.parse::<f32>().ok()?;
        if s.is_finite() {
            speed = s;
        }
    }
    if parts.next().is_some() {
        return None;
    }
    Some(WaveParams { amp, freq, speed })
}

fn parse_shake_amp(arg: &str) -> Option<f32> {
    let arg = arg.trim();
    if arg.is_empty() {
        return None;
    }
    let v = arg.parse::<f32>().ok()?;
    Some(if v.is_finite() { v.max(0.0) } else { DEFAULT_SHAKE_AMP })
}

fn parse_tag(inner: &str, icons: &TextIcons) -> Option<Token> {
    match inner {
        "/" => Some(Token::Tag(TagOp::PopAny)),
        "/color" | "/c" => Some(Token::Tag(TagOp::Pop(TagKind::Color))),
        "/wave" => Some(Token::Tag(TagOp::Pop(TagKind::Wave))),
        "/shake" => Some(Token::Tag(TagOp::Pop(TagKind::Shake))),
        "wave" => Some(Token::Tag(TagOp::PushWave(DEFAULT_WAVE))),
        "shake" => Some(Token::Tag(TagOp::PushShake(DEFAULT_SHAKE_AMP))),
        _ => {
            if let Some(rest) = inner.strip_prefix("color:").or_else(|| inner.strip_prefix("c:")) {
                parse_hex_color(rest).map(|c| Token::Tag(TagOp::PushColor(c)))
            } else if let Some(rest) = inner.strip_prefix("wave:") {
                parse_wave_params(rest).map(|w| Token::Tag(TagOp::PushWave(w)))
            } else if let Some(rest) = inner.strip_prefix("shake:") {
                parse_shake_amp(rest).map(|a| Token::Tag(TagOp::PushShake(a)))
            } else if let Some(name) = inner.strip_prefix("icon:") {
                icons.find(name).map(Token::Icon)
            } else {
                None
            }
        }
    }
}

/// Zero-allocation streaming token scanner over a byte range of rich-text markup.
struct TokenIter<'a> {
    text: &'a str,
    icons: &'a TextIcons,
    pos: usize,
    end: usize,
}

impl<'a> TokenIter<'a> {
    fn new(text: &'a str, icons: &'a TextIcons, start: usize, end: usize) -> Self {
        TokenIter { text, icons, pos: start, end }
    }

    fn next_token(&mut self) -> Option<(usize, usize, Token)> {
        if self.pos >= self.end {
            return None;
        }
        let start = self.pos;
        let bytes = &self.text.as_bytes()[..self.end];
        match bytes[start] {
            b'{' => {
                if bytes.get(start + 1) == Some(&b'{') {
                    self.pos = start + 2;
                    return Some((start, self.pos, Token::Char('{')));
                }
                if let Some(close) = find_tag_end(bytes, start + 1)
                    && let Some(tok) = parse_tag(&self.text[start + 1..close], self.icons)
                {
                    self.pos = close + 1;
                    return Some((start, self.pos, tok));
                }
                self.pos = start + 1;
                Some((start, self.pos, Token::Char('{')))
            }
            b'}' => {
                if bytes.get(start + 1) == Some(&b'}') {
                    self.pos = start + 2;
                    return Some((start, self.pos, Token::Char('}')));
                }
                self.pos = start + 1;
                Some((start, self.pos, Token::Char('}')))
            }
            _ => {
                let ch = self.text[start..self.end].chars().next()?;
                self.pos = start + ch.len_utf8();
                Some((start, self.pos, Token::Char(ch)))
            }
        }
    }
}

/// Infers inter-glyph spacing in pixels for inline icons to match the font's gap.
fn font_icon_gap(font: &Font) -> f32 {
    let mut best: Option<u8> = None;
    for c in ['M', 'W', 'H', '0'] {
        let g = font.glyph(c);
        if g.sprite.is_some() {
            let gap = g.advance.saturating_sub(g.width);
            best = Some(best.map_or(gap, |b| b.min(gap)));
        }
    }
    best.map_or(1.0, |g| g as f32)
}

/// Skips spaces (and passes over any interspersed style tags, which are later applied from the
/// skipped byte range) starting at a wrap break point.
fn skip_break_spaces(text: &str, icons: &TextIcons, from: usize) -> usize {
    let mut it = TokenIter::new(text, icons, from, text.len());
    while let Some((tok_start, _, tok)) = it.next_token() {
        match tok {
            Token::Char(' ') | Token::Tag(_) => {}
            _ => return tok_start,
        }
    }
    text.len()
}

/// Computes the next wrapped line starting at `start`: returns `(line_end, next_start, hard_break, width)`.
/// Mirrors `Font::next_break` while skipping zero-width tags and accounting for inline icon widths.
fn next_line(font: &Font, icons: &TextIcons, icon_gap: f32, text: &str, start: usize, wrap: Option<f32>) -> (usize, usize, bool, f32) {
    let (mut pen, mut prev, mut right) = (0.0f32, None::<char>, 0.0f32);
    let (mut brk, mut drawn, mut in_space) = (None::<(usize, f32)>, false, false);
    let mut it = TokenIter::new(text, icons, start, text.len());
    while let Some((tok_start, tok_end, tok)) = it.next_token() {
        match tok {
            Token::Tag(_) => {}
            Token::Char('\n') => {
                return (tok_start, tok_end, true, right);
            }
            Token::Char(c) => {
                if let Some(p) = prev {
                    pen += font.kern(p, c) as f32;
                }
                let g = font.glyph(c);
                if c == ' ' {
                    if drawn && !in_space {
                        brk = Some((tok_start, right));
                    }
                    in_space = true;
                } else {
                    if let Some(w) = wrap
                        && drawn
                        && g.sprite.is_some()
                        && pen + g.offset.0 as f32 + g.width as f32 > w
                    {
                        return match brk {
                            Some((end, width)) => {
                                let next = skip_break_spaces(text, icons, end);
                                (end, next, false, width)
                            }
                            None => (tok_start, tok_start, false, right),
                        };
                    }
                    in_space = false;
                    if g.sprite.is_some() {
                        drawn = true;
                        right = right.max(pen + g.offset.0 as f32 + g.width as f32);
                    }
                }
                pen += g.advance as f32;
                prev = Some(c);
            }
            Token::Icon(icon) => {
                let iw = icon.width as f32;
                if let Some(w) = wrap
                    && drawn
                    && pen + iw > w
                {
                    return match brk {
                        Some((end, width)) => {
                            let next = skip_break_spaces(text, icons, end);
                            (end, next, false, width)
                        }
                        None => (tok_start, tok_start, false, right),
                    };
                }
                in_space = false;
                drawn = true;
                right = right.max(pen + iw);
                pen += iw + icon_gap;
                prev = None;
            }
        }
    }
    (text.len(), text.len(), false, right)
}

/// Deterministic integer hash of `(tick, glyph_idx)` for whole-pixel `{shake}` jitter.
fn shake_hash(tick: u32, glyph_idx: u32) -> u64 {
    let mut x = ((tick as u64) << 32) | (glyph_idx as u64);
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn shake_offset(tick: u32, glyph_idx: usize, amp: f32, shake_scale: f32) -> (f32, f32) {
    let scale = if shake_scale.is_finite() { shake_scale } else { 1.0 };
    let raw = (amp * scale).abs();
    if !raw.is_finite() {
        return (0.0, 0.0);
    }
    let a = raw.round().min(1024.0) as i32;
    if a <= 0 {
        return (0.0, 0.0);
    }
    let h = shake_hash(tick, glyph_idx as u32);
    let span = (a as u64) * 2 + 1;
    let dx = ((h & 0xffff_ffff) % span) as i32 - a;
    let dy = ((h >> 32) % span) as i32 - a;
    (dx as f32, dy as f32)
}

fn wave_offset(time: f32, glyph_idx: usize, wave: WaveParams, wave_scale: f32) -> f32 {
    let scale = if wave_scale.is_finite() { wave_scale } else { 1.0 };
    let amp = wave.amp * scale;
    if !amp.is_finite() || amp == 0.0 || !time.is_finite() {
        return 0.0;
    }
    let phase = time * wave.speed + glyph_idx as f32 * wave.freq;
    if !phase.is_finite() {
        return 0.0;
    }
    (amp.clamp(-1024.0, 1024.0) * phase.sin()).round()
}

fn sanitize_color(c: Color) -> Color {
    let ch = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
    Color::linear(ch(c.r), ch(c.g), ch(c.b))
}

/// Tiny stack-allocated cache reusing `FxEntry` indices across identical `(color, outline)` pairs.
struct FxCache {
    slots: [(Color, Option<Color>, u16); 4],
    len: usize,
    cursor: usize,
}

impl FxCache {
    fn new() -> Self {
        FxCache {
            slots: [(Color::WHITE, None, 0); 4],
            len: 0,
            cursor: 0,
        }
    }

    fn get_or_push(&mut self, fx: &mut Vec<FxEntry>, dropped: &mut u32, color: Color, outline: Option<Color>) -> u16 {
        let color = sanitize_color(color);
        let outline = outline.map(sanitize_color);
        if color == Color::WHITE && outline.is_none() {
            return 0;
        }
        for &(c, o, idx) in &self.slots[..self.len] {
            if c == color && o == outline {
                return idx;
            }
        }
        if fx.len() >= fx.capacity() {
            *dropped += 1;
            return 0;
        }
        let mut entry = FxEntry {
            tint: [color.r, color.g, color.b, 0.0],
            ..FxEntry::IDENTITY
        };
        if let Some(o) = outline {
            entry.outline = [o.r, o.g, o.b, 2.0];
        }
        fx.push(entry);
        let idx = (fx.len() - 1) as u16;
        if self.len < self.slots.len() {
            self.slots[self.len] = (color, outline, idx);
            self.len += 1;
        } else {
            self.slots[self.cursor] = (color, outline, idx);
            self.cursor = (self.cursor + 1) % self.slots.len();
        }
        idx
    }
}

/// Pure-CPU Rich Text measurement: bounding size, visible character count (including icons), and line count.
pub(crate) fn measure(font: &Font, icons: &TextIcons, width: f32, text: &str) -> RichTextMetrics {
    let wrap = (width > 0.0 && width.is_finite()).then_some(width);
    let icon_gap = font_icon_gap(font);
    let mut max_w = 0.0f32;
    let mut lines = 0u32;
    let mut at = 0usize;
    loop {
        let (end, next, hard, lw) = next_line(font, icons, icon_gap, text, at, wrap);
        max_w = max_w.max(lw);
        lines += 1;
        let done = (next >= text.len() && !hard) || end >= text.len();
        at = next;
        if done {
            break;
        }
    }
    let mut visible_chars = 0usize;
    let mut it = TokenIter::new(text, icons, 0, text.len());
    while let Some((_, _, tok)) = it.next_token() {
        match tok {
            Token::Char('\n') | Token::Tag(_) => {}
            Token::Char(_) | Token::Icon(_) => visible_chars += 1,
        }
    }
    RichTextMetrics {
        size: Vec2::new(max_w, lines as f32 * font.line_height()),
        visible_chars,
        lines,
    }
}

/// Emits Rich Text glyph and icon sprites into `list` with zero heap allocations.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    list: &mut Vec<SpriteInstance>,
    fx: &mut Vec<FxEntry>,
    dropped: &mut u32,
    font: &Font,
    icons: &TextIcons,
    pos: Vec2,
    width: f32,
    align: Align,
    text: &str,
    style: RichTextStyle,
    time: f32,
    tick: u32,
    overlay: bool,
) {
    if !pos.is_finite() {
        return;
    }
    let reveal_limit = style.reveal.unwrap_or(usize::MAX);
    if reveal_limit == 0 {
        return;
    }
    let wrap = (width > 0.0 && width.is_finite()).then_some(width);
    let icon_gap = font_icon_gap(font);
    let line_h = font.line_height();
    let layer = if overlay { 0 } else { style.layer };
    let base_flags = if !overlay && style.unlit { UNLIT } else { 0 };
    let mut stack = StyleStack::new(style.color);
    let mut fx_cache = FxCache::new();
    let mut char_idx = 0usize;
    let mut line_no = 0u32;
    let mut at = 0usize;

    loop {
        let (end, next, hard, lw) = next_line(font, icons, icon_gap, text, at, wrap);
        let room = wrap.unwrap_or(lw) - lw;
        let left = pos.x
            + match align {
                Align::Left => 0.0,
                Align::Center => (room * 0.5).floor(),
                Align::Right => room,
            };
        let top = pos.y + line_no as f32 * line_h;
        let (mut pen, mut prev) = (0.0f32, None::<char>);

        let mut it = TokenIter::new(text, icons, at, end);
        while let Some((_, _, tok)) = it.next_token() {
            match tok {
                Token::Tag(op) => stack.apply(op),
                Token::Char('\n') => {}
                Token::Char(c) => {
                    if let Some(p) = prev {
                        pen += font.kern(p, c) as f32;
                    }
                    let g = font.glyph(c);
                    if char_idx >= reveal_limit {
                        return;
                    }
                    if let Some(sprite) = g.sprite {
                        let mut dx = 0.0f32;
                        let mut dy = 0.0f32;
                        if let Some(wave) = stack.wave() {
                            dy += wave_offset(time, char_idx, wave, style.wave_scale);
                        }
                        if let Some(amp) = stack.shake() {
                            let (sx, sy) = shake_offset(tick, char_idx, amp, style.shake_scale);
                            dx += sx;
                            dy += sy;
                        }
                        let fx_idx = fx_cache.get_or_push(fx, dropped, stack.color(), style.outline);
                        let flags = base_flags | if style.outline.is_some() && fx_idx != 0 { OUTLINE } else { 0 };
                        if list.len() < list.capacity() {
                            list.push(SpriteInstance {
                                pos: [left + pen + g.offset.0 as f32 + dx, top + g.offset.1 as f32 + dy],
                                sprite: sprite.0,
                                fx: fx_idx,
                                layer,
                                order: 0,
                                flags,
                                opacity: style.opacity,
                            });
                        } else {
                            *dropped += 1;
                        }
                    }
                    pen += g.advance as f32;
                    prev = Some(c);
                    char_idx += 1;
                }
                Token::Icon(icon) => {
                    if char_idx >= reveal_limit {
                        return;
                    }
                    let mut dx = 0.0f32;
                    let mut dy = 0.0f32;
                    if let Some(wave) = stack.wave() {
                        dy += wave_offset(time, char_idx, wave, style.wave_scale);
                    }
                    if let Some(amp) = stack.shake() {
                        let (sx, sy) = shake_offset(tick, char_idx, amp, style.shake_scale);
                        dx += sx;
                        dy += sy;
                    }
                    let y_off = ((line_h - icon.height as f32) * 0.5).floor();
                    let fx_idx = fx_cache.get_or_push(fx, dropped, Color::WHITE, style.outline);
                    let flags = base_flags | if style.outline.is_some() && fx_idx != 0 { OUTLINE } else { 0 };
                    if list.len() < list.capacity() {
                        list.push(SpriteInstance {
                            pos: [left + pen + dx + icon.pivot.0 as f32, top + y_off + dy + icon.pivot.1 as f32],
                            sprite: icon.sprite.0,
                            fx: fx_idx,
                            layer,
                            order: 0,
                            flags,
                            opacity: style.opacity,
                        });
                    } else {
                        *dropped += 1;
                    }
                    pen += icon.width as f32 + icon_gap;
                    prev = None;
                    char_idx += 1;
                }
            }
        }

        // Advance style tags and visible char index across any spaces/tags consumed at the wrap break.
        if next > end {
            let mut gap = TokenIter::new(text, icons, end, next);
            while let Some((_, _, tok)) = gap.next_token() {
                match tok {
                    Token::Tag(op) => stack.apply(op),
                    Token::Char('\n') => {}
                    Token::Char(_) | Token::Icon(_) => {
                        char_idx += 1;
                        if char_idx >= reveal_limit {
                            return;
                        }
                    }
                }
            }
        }

        let done = (next >= text.len() && !hard) || end >= text.len();
        at = next;
        line_no += 1;
        if done {
            break;
        }
    }
}
