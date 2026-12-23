//! Bitmap fonts (SPEC 8.9): a sprite per glyph, how far each one advances, kerning, and
//! the layout of lines.
//!
//! A font comes from an image laid out as a grid of equal cells, one character per cell in
//! the order a `FontGrid` names them, or from a BMFont `.fnt` file (text, XML or binary
//! form) and its page images. A grid glyph's sprite is its cell trimmed to its opaque columns, and its advance
//! is that width plus a gap, unless the grid gives one advance for every glyph. The
//! renderer keeps every font it has (`Renderer::add_font`), so `frame.text_in(font, pos,
//! text)` can draw by `FontId`; the built-in 3×5 font is `FontId::BUILTIN`.
//!
//! `Font::lines` breaks text into lines: at each `\n`, and, given a width, at the last
//! space that keeps a line within it (a word wider than the width is split). Drawing and
//! measuring both use it, so what `Font::measure` reports is what is drawn.

use super::atlas::Sprite;
use glam::Vec2;

pub use voidlith_sim::types::FontId;

/// The right to remove one font from the renderer. `Renderer::add_font_leased` returns it and
/// `Renderer::remove_font` consumes it, so a font is removed once, and only by the holder.
#[derive(Debug)]
pub struct FontLease(pub(crate) FontId);

impl FontLease {
    /// The font this lease removes.
    pub fn id(&self) -> FontId {
        self.0
    }
}

/// One character of a font.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Glyph {
    /// Its picture; `None` for a character that draws nothing (space).
    pub sprite: Option<Sprite>,
    /// Where the picture's top-left is drawn, from the pen at the top of the line.
    pub offset: (i8, i8),
    /// The picture's width in pixels: where the glyph ends, for measuring a line.
    pub width: u8,
    /// How far the pen moves after it, in pixels.
    pub advance: u8,
}

/// Where the lines of a text box sit in its width (`Frame::text_box`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    /// Each line centred, rounded down to a whole pixel.
    Center,
    Right,
}

/// How an image holds a font: which characters, in order, left to right and then down,
/// in cells of one size.
#[derive(Clone, Debug, PartialEq)]
pub struct FontGrid {
    /// The characters of the cells, in order. A cell past the last character is ignored.
    pub chars: String,
    /// The size of a cell in pixels.
    pub cell: (u32, u32),
    /// One advance for every glyph (a monospaced font). `None`, the default, measures each
    /// glyph's opaque columns and adds `gap`.
    pub advance: Option<u32>,
    /// The pixels left between two glyphs of a proportional font. 1.
    pub gap: u32,
    /// The advance of a character whose cell is empty, such as space. Half the cell's width.
    pub space: Option<u32>,
    /// From one line to the next. The cell's height plus 1.
    pub line_height: Option<u32>,
    /// Kerning pairs: the pen moves `amount` more between the first character and the second.
    pub kerning: Vec<(char, char, i32)>,
}

impl FontGrid {
    /// The printable ASCII characters, space to `~`, in order: the layout of most font
    /// sheets, and of `assets/fonts/small.png`.
    pub const ASCII: &'static str = " !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~";

    /// A grid of `chars` in cells of `w` by `h` pixels, proportional, with a gap of 1.
    pub fn new(chars: &str, w: u32, h: u32) -> FontGrid {
        FontGrid { chars: chars.to_string(), cell: (w, h), advance: None, gap: 1, space: None, line_height: None, kerning: Vec::new() }
    }

    /// Printable ASCII (`FontGrid::ASCII`) in cells of `w` by `h` pixels.
    pub fn ascii(w: u32, h: u32) -> FontGrid {
        FontGrid::new(FontGrid::ASCII, w, h)
    }

    pub fn monospace(mut self, advance: u32) -> FontGrid {
        self.advance = Some(advance);
        self
    }

    pub fn gap(mut self, gap: u32) -> FontGrid {
        self.gap = gap;
        self
    }

    pub fn space(mut self, advance: u32) -> FontGrid {
        self.space = Some(advance);
        self
    }

    pub fn line_height(mut self, height: u32) -> FontGrid {
        self.line_height = Some(height);
        self
    }

    /// Adds a kerning pair: `amount` pixels more between `a` and a following `b`.
    pub fn kern(mut self, a: char, b: char, amount: i32) -> FontGrid {
        self.kerning.push((a, b, amount));
        self
    }

    /// The line height this grid gives its font.
    #[doc(hidden)]
    pub fn line(&self) -> u32 {
        self.line_height.unwrap_or(self.cell.1 + 1)
    }
}

/// The built-in font with lower case, `assets/fonts/small.png`, built into the library.
#[doc(hidden)]
pub const SMALL_PNG: &[u8] = include_bytes!("../../../assets/fonts/small.png");

/// Its kerning: a `T`, `V`, `Y`, `F`, `P` or `r` tucks the next character under its arm, and
/// an `L` lets a tall letter close up. The same pairs are in `assets/fonts/small.fnt`.
pub const SMALL_KERNING: [(char, char, i32); 34] = [
    ('T', 'a', -1), ('T', 'c', -1), ('T', 'e', -1), ('T', 'o', -1), ('T', 's', -1), ('T', 'u', -1), ('T', 'y', -1), ('T', '.', -1), ('T', ',', -1),
    ('V', 'a', -1), ('V', 'e', -1), ('V', 'o', -1), ('Y', 'a', -1), ('Y', 'e', -1), ('Y', 'o', -1), ('Y', '.', -1),
    ('F', 'a', -1), ('F', 'e', -1), ('F', 'o', -1), ('F', '.', -1), ('F', ',', -1), ('P', '.', -1), ('P', ',', -1),
    ('L', 'T', -1), ('L', 'V', -1), ('L', 'Y', -1), ('r', '.', -1), ('r', ',', -1),
    ('f', 'a', -1), ('f', 'e', -1), ('f', 'o', -1), ('A', 'V', -1), ('A', 'Y', -1), ('A', 'T', -1),
];

/// The size of a glyph cell of `SMALL_PNG`, in pixels.
pub const SMALL_CELL: (u32, u32) = (6, 7);

/// How `SMALL_PNG` is laid out: printable ASCII in cells of `SMALL_CELL`, with `SMALL_KERNING`.
pub fn small_grid() -> FontGrid {
    let mut grid = FontGrid::ascii(SMALL_CELL.0, SMALL_CELL.1);
    grid.kerning = SMALL_KERNING.to_vec();
    grid
}

/// A glyph cut from an image, with where it sits and how far it advances. Nothing has
/// touched the GPU yet. `w` is 0 for a glyph that draws nothing.
#[doc(hidden)]
pub struct GlyphImage {
    pub ch: char,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    pub offset: (i32, i32),
    pub advance: u32,
}

/// Cuts every character's cell out of an image of `w` by `h` straight-alpha RGBA pixels.
#[doc(hidden)]
pub fn cut_grid(w: u32, h: u32, rgba: &[u8], grid: &FontGrid) -> Result<Vec<GlyphImage>, String> {
    let (cw, ch) = grid.cell;
    if cw == 0 || ch == 0 {
        return Err("a font's cells must be at least 1 pixel".into());
    }
    let (cols, rows) = (w / cw, h / ch);
    let count = grid.chars.chars().count() as u32;
    if count > cols * rows {
        return Err(format!("the font names {count} characters, but its {w}x{h} image holds only {} cells of {cw}x{ch}", cols * rows));
    }
    let space = grid.space.unwrap_or((cw / 2).max(1));
    let opaque = |x: u32, y: u32| rgba[((y * w + x) * 4 + 3) as usize] != 0;
    let mut out = Vec::with_capacity(count as usize);
    for (i, c) in grid.chars.chars().enumerate() {
        let (x0, y0) = ((i as u32 % cols) * cw, (i as u32 / cols) * ch);
        let lit: Vec<u32> = (0..cw).filter(|&x| (0..ch).any(|y| opaque(x0 + x, y0 + y))).collect();
        let (left, right) = match (lit.first(), lit.last()) {
            (Some(&l), Some(&r)) => (l, r + 1),
            _ => {
                out.push(GlyphImage { ch: c, w: 0, h: ch, rgba: Vec::new(), offset: (0, 0), advance: grid.advance.unwrap_or(space) });
                continue;
            }
        };
        let gw = right - left;
        let mut px = Vec::with_capacity((gw * ch * 4) as usize);
        for y in 0..ch {
            let start = (((y0 + y) * w + x0 + left) * 4) as usize;
            px.extend_from_slice(&rgba[start..start + (gw * 4) as usize]);
        }
        out.push(GlyphImage { ch: c, w: gw, h: ch, rgba: px, offset: (0, 0), advance: grid.advance.unwrap_or(gw + grid.gap) });
    }
    Ok(out)
}

#[doc(hidden)]
pub use voidlith_sim::assets::bmfont::{BmChar, BmFont, parse_bmfont};

/// Cuts each character of a BMFont out of its page; `pages` are the page images in order.
/// A character whose `chnl` names one channel is cut from that channel alone: its value is
/// the alpha of a white pixel. Any other `chnl` is cut as the page's RGBA.
#[doc(hidden)]
pub fn cut_bmfont(font: &BmFont, pages: &[(u32, u32, Vec<u8>)]) -> Result<Vec<GlyphImage>, String> {
    let mut out = Vec::with_capacity(font.chars.len());
    for c in &font.chars {
        let (pw, ph, rgba) = &pages[c.page];
        if c.x + c.w > *pw || c.y + c.h > *ph {
            return Err(format!("character {:?} at {},{} size {}x{} is outside its {pw}x{ph} page", c.ch, c.x, c.y, c.w, c.h));
        }
        let (w, h) = if c.w == 0 || c.h == 0 { (0, 0) } else { (c.w, c.h) };
        let channel = match c.chnl {
            1 => Some(2),
            2 => Some(1),
            4 => Some(0),
            8 => Some(3),
            _ => None,
        };
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let start = (((c.y + y) * pw + c.x) * 4) as usize;
            let row = &rgba[start..start + (w * 4) as usize];
            match channel {
                None => px.extend_from_slice(row),
                Some(k) => px.extend(row.chunks_exact(4).flat_map(|p| [255, 255, 255, p[k]])),
            }
        }
        out.push(GlyphImage { ch: c.ch, w, h, rgba: px, offset: c.offset, advance: c.advance });
    }
    Ok(out)
}

/// A bitmap font: a glyph for each character it has, a fallback for the rest, and how
/// much closer or further apart pairs of characters sit.
#[derive(Clone, Debug)]
pub struct Font {
    ascii: [Glyph; 128],
    /// Characters past ASCII, sorted.
    others: Vec<(char, Glyph)>,
    /// What a character the font lacks draws: its `?`, or nothing.
    fallback: Glyph,
    line_height: f32,
    /// Kerning pairs, sorted: the pen moves this much more between the two characters.
    kerning: Vec<((char, char), i8)>,
    /// Bit `c` is set for each ASCII character that begins a kerning pair, so that most
    /// characters skip the search. A pair beginning past ASCII is always searched.
    kerned: u128,
}

impl Font {
    /// A font from glyphs cut by `cut_grid` or `cut_bmfont`, the sprites they were put in
    /// (`None` for glyphs that draw nothing), a line height and kerning pairs.
    #[doc(hidden)]
    pub fn assemble(glyphs: &[GlyphImage], sprites: &[Option<Sprite>], line_height: u32, kerning: &[(char, char, i32)]) -> Font {
        let mut font = Font { ascii: [Glyph::default(); 128], others: Vec::new(), fallback: Glyph::default(), line_height: line_height as f32, kerning: Vec::new(), kerned: 0 };
        let small = |v: i32| v.clamp(i8::MIN as i32, i8::MAX as i32) as i8;
        for (g, &sprite) in glyphs.iter().zip(sprites) {
            let width = if sprite.is_some() { g.w.min(255) as u8 } else { 0 };
            font.set(g.ch, Glyph { sprite, offset: (small(g.offset.0), small(g.offset.1)), width, advance: g.advance.min(255) as u8 });
        }
        let space = font.find(' ').map_or(3, |g| g.advance);
        font.fallback = font.find('?').unwrap_or(Glyph { advance: space, ..Glyph::default() });
        font.kerning = kerning.iter().filter(|k| k.2 != 0).map(|&(a, b, k)| ((a, b), small(k))).collect();
        font.kerning.sort_by_key(|k| k.0);
        font.kerning.dedup_by_key(|k| k.0);
        font.kerned = font.kerning.iter().filter(|k| (k.0.0 as u32) < 128).fold(0, |bits, k| bits | 1 << k.0.0 as u32);
        font
    }

    /// The built-in font, whose 64 glyphs (space to `_`) are the sprites from `base` on.
    #[doc(hidden)]
    pub fn builtin(base: u16) -> Font {
        let mut font = Font { ascii: [Glyph::default(); 128], others: Vec::new(), fallback: Glyph::default(), line_height: 6.0, kerning: Vec::new(), kerned: 0 };
        for i in 0..64u16 {
            let sprite = (i != 0).then_some(Sprite(base + i));
            font.ascii[32 + i as usize] = Glyph { sprite, offset: (0, 0), width: if i == 0 { 0 } else { 3 }, advance: 4 };
        }
        for c in b'a'..=b'z' {
            font.ascii[c as usize] = font.ascii[c.to_ascii_uppercase() as usize];
        }
        font.fallback = font.ascii[b'?' as usize];
        font
    }

    fn set(&mut self, c: char, g: Glyph) {
        if (c as u32) < 128 {
            self.ascii[c as usize] = g;
        } else {
            match self.others.binary_search_by_key(&c, |&(k, _)| k) {
                Ok(i) => self.others[i].1 = g,
                Err(i) => self.others.insert(i, (c, g)),
            }
        }
    }

    fn find(&self, c: char) -> Option<Glyph> {
        if (c as u32) < 128 {
            let g = self.ascii[c as usize];
            (g.advance > 0 || g.sprite.is_some()).then_some(g)
        } else {
            self.others.binary_search_by_key(&c, |&(k, _)| k).ok().map(|i| self.others[i].1)
        }
    }

    /// The glyph `c` draws: its own, or the fallback (the font's `?`) if it has none.
    pub fn glyph(&self, c: char) -> Glyph {
        self.find(c).unwrap_or(self.fallback)
    }

    /// How much more the pen moves between `a` and `b` than `a`'s advance: negative to
    /// tuck them together. 0 for most pairs.
    pub fn kern(&self, a: char, b: char) -> i8 {
        if self.kerning.is_empty() || (a as u32) < 128 && self.kerned & 1 << a as u32 == 0 {
            return 0;
        }
        self.kerning.binary_search_by_key(&(a, b), |k| k.0).map_or(0, |i| self.kerning[i].1)
    }

    /// From one line to the next, in pixels.
    pub fn line_height(&self) -> f32 {
        self.line_height
    }

    /// Calls `f(c, glyph, x)` for each character of one line, with the pen at `x` from the
    /// line's left, kerning applied. Returns where the line's last picture ends: its width.
    #[doc(hidden)]
    pub fn walk(&self, line: &str, mut f: impl FnMut(char, Glyph, f32)) -> f32 {
        let (mut pen, mut right, mut prev) = (0.0f32, 0.0f32, None);
        for c in line.chars() {
            if let Some(p) = prev {
                pen += self.kern(p, c) as f32;
            }
            let g = self.glyph(c);
            f(c, g, pen);
            if g.sprite.is_some() {
                right = right.max(pen + g.offset.0 as f32 + g.width as f32);
            }
            pen += g.advance as f32;
            prev = Some(c);
        }
        right
    }

    /// The width of `text` in pixels: of its widest line, from the pen at its left to where
    /// its last picture ends. Lines break only at `\n`.
    pub fn width(&self, text: &str) -> f32 {
        self.measure(text, None).x
    }

    /// The size of `text` laid out as `Frame::text_box` lays it out: the widest line, and the
    /// line height times the number of lines. With a width, lines also wrap within it.
    pub fn measure(&self, text: &str, wrap: Option<f32>) -> Vec2 {
        let (mut w, mut n) = (0.0f32, 0u32);
        for (_, lw) in self.lines(text, wrap) {
            w = w.max(lw);
            n += 1;
        }
        Vec2::new(w, n as f32 * self.line_height)
    }

    /// The lines of `text` and their widths. A line ends at each `\n`; with a width, also at
    /// the last space before a word that would take it past the width (the spaces there
    /// are dropped), or, for a word wider than the whole width, before the character that
    /// would. Allocates nothing.
    pub fn lines<'a>(&'a self, text: &'a str, wrap: Option<f32>) -> Lines<'a> {
        Lines { font: self, text, at: 0, wrap, done: false }
    }

    /// Where the line starting at `start` ends, where the next one starts, whether it ended
    /// at a `\n`, and its width.
    fn next_break(&self, text: &str, start: usize, wrap: Option<f32>) -> (usize, usize, bool, f32) {
        let s = &text[start..];
        let (mut pen, mut prev, mut right) = (0.0f32, None, 0.0f32);
        // `brk` is where the latest run of spaces after something drawn begins, and how wide
        // the line is up to it.
        let (mut brk, mut drawn, mut in_space) = (None, false, false);
        for (i, c) in s.char_indices() {
            if c == '\n' {
                return (start + i, start + i + 1, true, right);
            }
            if let Some(p) = prev {
                pen += self.kern(p, c) as f32;
            }
            let g = self.glyph(c);
            if c == ' ' {
                if drawn && !in_space {
                    brk = Some((i, right));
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
                            let next = s[end..].find(|c: char| c != ' ').map_or(s.len(), |k| end + k);
                            (start + end, start + next, false, width)
                        }
                        None => (start + i, start + i, false, right),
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
        (text.len(), text.len(), false, right)
    }
}

/// The lines of a text: see `Font::lines`.
pub struct Lines<'a> {
    font: &'a Font,
    text: &'a str,
    at: usize,
    wrap: Option<f32>,
    done: bool,
}

impl<'a> Iterator for Lines<'a> {
    type Item = (&'a str, f32);
    fn next(&mut self) -> Option<(&'a str, f32)> {
        if self.done {
            return None;
        }
        let (end, next, hard, width) = self.font.next_break(self.text, self.at, self.wrap);
        let line = self.text[self.at..end].trim_end_matches(' ');
        self.done = next >= self.text.len() && !hard || end >= self.text.len();
        self.at = next;
        Some((line, width))
    }
}
