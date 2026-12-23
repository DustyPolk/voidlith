//! Nine-slice panels (SPEC 8.4, 17.1): a picture cut in a three by three grid, drawn at any
//! size for menus and text boxes. The corners are drawn as they are; the top and bottom edges
//! repeat across, the left and right edges down, and the middle both ways. The last repeat
//! that does not fit whole is cropped (`SpriteBuilder::crop`), so every pixel of the panel is
//! a pixel of the picture: nothing is stretched.

use super::frame::{Frame, FrameData, FxEntry, SpriteBuilder, SpriteInstance};
use voidlith_sim::assets::Rect;
use voidlith_sim::color::Color;

pub use voidlith_sim::types::Panel;

/// Where the pieces of one row or column go: (offset, which of the three, crop or 0).
struct Spans {
    sizes: [u32; 3],
    /// Length of the middle part.
    middle: u32,
    /// Offset reached in the middle part, then `u32::MAX` once the far piece is out.
    at: u32,
    started: bool,
}

impl Spans {
    fn new(sizes: [u32; 3], len: u32) -> Spans {
        Spans { sizes, middle: len - sizes[0] - sizes[2], at: 0, started: false }
    }
}

impl Iterator for Spans {
    type Item = (u32, usize, u32);
    fn next(&mut self) -> Option<Self::Item> {
        let [near, mid, far] = self.sizes;
        if !self.started {
            self.started = true;
            if near > 0 {
                return Some((0, 0, 0));
            }
        }
        if self.at < self.middle {
            let off = self.at;
            let part = (self.middle - off).min(mid);
            self.at += mid;
            return Some((near + off, 1, if part < mid { part } else { 0 }));
        }
        if self.at != u32::MAX {
            self.at = u32::MAX;
            if far > 0 {
                return Some((near + self.middle, 2, 0));
            }
        }
        None
    }
}

impl<'a> Frame<'a> {
    /// Draws a panel in the world, filling `rect` (its top-left corner and its size, in
    /// pixels), lit as any sprite is. It is never smaller than its corners (`Panel::fit`).
    /// Every piece is a sprite of the frame's sprite list; a list or effect table that is
    /// full drops pieces and counts them as dropped.
    pub fn panel(&mut self, panel: &Panel, rect: Rect) -> PanelBuilder<'_> {
        self.panel_in(panel, rect, false)
    }

    /// Draws a panel on the overlay, in screen pixels: unlit and never quantized, for menus,
    /// text boxes and the frames round them.
    pub fn ui_panel(&mut self, panel: &Panel, rect: Rect) -> PanelBuilder<'_> {
        self.panel_in(panel, rect, true)
    }

    fn panel_in(&mut self, panel: &Panel, rect: Rect, ui: bool) -> PanelBuilder<'_> {
        let FrameData { sprites, overlay, fx, dropped, .. } = &mut *self.d;
        let list = if ui { overlay } else { sprites };
        let start = list.len();
        let (w, h) = panel.fit(rect.w, rect.h);
        // The pieces of the last column or row that is cut short share an effect entry for
        // each crop: at most three, by (cropped across, cropped down).
        let mut crops: [Option<u16>; 4] = [Some(0), None, None, None];
        for (y, row, crop_h) in Spans::new(panel.rows, h) {
            for (x, col, crop_w) in Spans::new(panel.columns, w) {
                let group = (crop_w > 0) as usize + 2 * (crop_h > 0) as usize;
                if crops[group].is_none() && fx.len() < fx.capacity() {
                    fx.push(FxEntry { crop: [crop_w as f32, crop_h as f32, 0.0, 0.0], ..FxEntry::IDENTITY });
                    crops[group] = Some((fx.len() - 1) as u16);
                }
                match crops[group] {
                    Some(entry) if list.len() < list.capacity() => list.push(SpriteInstance {
                        pos: [(rect.x + x as i32) as f32, (rect.y + y as i32) as f32],
                        sprite: panel.pieces[row * 3 + col].0,
                        fx: entry,
                        layer: 0,
                        order: 0,
                        flags: 0,
                        opacity: 255,
                    }),
                    _ => *dropped += 1,
                }
            }
        }
        PanelBuilder { pieces: &mut list[start..], fx, dropped }
    }
}

/// Settings for every piece of a panel (`Frame::panel`): each method does what the same
/// method of `SpriteBuilder` does, to all of them.
pub struct PanelBuilder<'a> {
    pieces: &'a mut [SpriteInstance],
    fx: &'a mut Vec<FxEntry>,
    dropped: &'a mut u32,
}

impl<'a> PanelBuilder<'a> {
    /// Applies `f` to the first piece of each crop as a sprite, then gives the other pieces
    /// of that crop what it set: the pieces of one crop share one effect entry.
    fn each(self, f: impl Fn(SpriteBuilder<'_>) -> SpriteBuilder<'_>) -> Self {
        let mut groups: [Option<u16>; 4] = [None; 4];
        for p in self.pieces.iter() {
            if !groups.contains(&Some(p.fx))
                && let Some(free) = groups.iter_mut().find(|g| g.is_none())
            {
                *free = Some(p.fx);
            }
        }
        for was in groups.into_iter().flatten() {
            let Some(first) = self.pieces.iter().position(|p| p.fx == was) else { continue };
            let (head, rest) = self.pieces[first..].split_at_mut(1);
            f(SpriteBuilder::detached(&mut head[0], &mut *self.fx, &mut *self.dropped));
            let set = head[0];
            for p in rest.iter_mut().filter(|p| p.fx == was) {
                (p.fx, p.layer, p.order, p.flags, p.opacity) = (set.fx, set.layer, set.order, set.flags, set.opacity);
            }
        }
        self
    }

    /// How many pieces were drawn.
    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    pub fn layer(self, layer: u8) -> Self {
        self.each(|s| s.layer(layer))
    }
    pub fn order(self, order: u8) -> Self {
        self.each(|s| s.order(order))
    }
    pub fn unlit(self) -> Self {
        self.each(|s| s.unlit())
    }
    pub fn casts_shadow(self) -> Self {
        self.each(|s| s.casts_shadow())
    }
    pub fn opacity(self, a: f32) -> Self {
        self.each(|s| s.opacity(a))
    }
    pub fn tint(self, c: Color) -> Self {
        self.each(|s| s.tint(c))
    }
    pub fn flash(self, c: Color, amount: f32) -> Self {
        self.each(|s| s.flash(c, amount))
    }
    pub fn emissive(self, strength: f32) -> Self {
        self.each(|s| s.emissive(strength))
    }
    pub fn gloss(self, gloss: f32) -> Self {
        self.each(|s| s.gloss(gloss))
    }
}
