//! Pure CPU sprite-sheet metadata and animation playback (`SpriteSheet`, `Anim`, `Slice`,
//! `Tag`, `Pivot`, `Rect`, `SheetId`). Touches no GPU or `Renderer` state.

use crate::types::{Panel, Sprite};
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

/// Which pixel of an image lands on the position it is drawn at.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Pivot {
    TopLeft,
    Center,
    BottomCenter,
    At(i32, i32),
}

impl Pivot {
    #[doc(hidden)]
    pub fn resolve(self, w: u32, h: u32) -> (i32, i32) {
        match self {
            Pivot::TopLeft => (0, 0),
            Pivot::Center => (w as i32 / 2, h as i32 / 2),
            Pivot::BottomCenter => (w as i32 / 2, h as i32),
            Pivot::At(x, y) => (x, y),
        }
    }
}

/// A rectangle in pixels relative to a sprite's pivot, which is the position the sprite is
/// drawn at. `x` grows to the right and `y` downwards.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// The rectangle for a sprite drawn with `flip_x`.
    pub fn flipped_x(self) -> Rect {
        Rect { x: -(self.x + self.w), ..self }
    }

    /// The world-space corners (min, max) for a sprite drawn at `pos`.
    pub fn at(self, pos: Vec2) -> (Vec2, Vec2) {
        let min = pos + Vec2::new(self.x as f32, self.y as f32);
        (min, min + Vec2::new(self.w as f32, self.h as f32))
    }
}

/// The order a tag plays its frames in, as Aseprite plays them.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum AnimDirection {
    /// `from` up to `to`.
    #[default]
    Forward,
    /// `to` down to `from`.
    Reverse,
    /// `from` up to `to`, then back down, without showing the end frames twice.
    PingPong,
    /// `to` down to `from`, then back up.
    PingPongReverse,
}

/// A slice of an Aseprite file: a named rectangle that may move, change size or vanish from
/// frame to frame. Names need not be unique.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Slice {
    pub name: String,
    /// Its user data text, trimmed; `None` when it has none.
    pub data: Option<String>,
    /// Its key on each frame: the last key Aseprite has for it at or before that frame;
    /// `None` on the frames before its first key.
    pub keys: Vec<Option<SliceKey>>,
}

/// A slice on one frame.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SliceKey {
    /// The rectangle, relative to the frame's pivot like the boxes of `SpriteSheet::hitbox`.
    pub rect: Rect,
    /// The middle of its nine-slice grid, relative to the rectangle's top-left; `None` when
    /// it has no nine-slice data.
    pub center: Option<Rect>,
    /// Its pivot point, relative to the rectangle's top-left; `None` when it has none.
    pub pivot: Option<(i32, i32)>,
}

impl Slice {
    /// Its key on a frame; `None` before its first key or past the last frame.
    pub fn on(&self, frame: usize) -> Option<&SliceKey> {
        self.keys.get(frame)?.as_ref()
    }
}

/// Whether a slice's name is `name`, ignoring letter case and spaces round it.
fn named(slice: &str, name: &str) -> bool {
    slice.trim().eq_ignore_ascii_case(name.trim())
}

/// A named frame range from an Aseprite file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub from: usize,
    pub to: usize,
    pub direction: AnimDirection,
    /// How many passes it plays before it stops on its last frame; 0 plays it forever.
    /// In ping-pong each way is a pass, as in Aseprite: 2 plays there and back once.
    pub repeat: u16,
    /// The tag's user data text, reported as a frame event at the start of each pass.
    pub event: Option<String>,
}

/// Index of a sprite sheet in the asset store.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SheetId(pub u16);

/// All frames of one Aseprite file.
#[derive(Clone, Debug, Default)]
pub struct SpriteSheet {
    pub frames: Vec<Sprite>,
    pub durations_ms: Vec<u32>,
    pub tags: Vec<Tag>,
    /// Canvas size in pixels.
    pub size: (u32, u32),
    /// Every slice, in the file's order, keyed per frame.
    pub slices: Vec<Slice>,
    /// A panel for each slice with nine-slice data, with the slice's name, in the order of
    /// `slices`.
    pub panels: Vec<(String, Panel)>,
    /// Frame events: the user data text of a cel, by frame, in frame order. A frame may have
    /// several, one for each of its cels that has text.
    pub events: Vec<(usize, String)>,
}

/// `Anim::tag` of an animation that plays no tag: the whole sheet, or a range set by hand.
pub const NO_TAG: u16 = u16::MAX;

/// Playback position within a sheet. Plain data; advance it in `update`.
///
/// It plays its range in its direction, as Aseprite does, `repeat` passes or forever. An
/// animation made from a tag reads the tag's range, direction and repeat count from the
/// sheet again on each `tick`, so a saved change to the file applies while it plays.
#[derive(Copy, Clone, Debug)]
pub struct Anim {
    pub from: u16,
    pub to: u16,
    /// The frame it shows.
    pub frame: u16,
    pub elapsed_ms: f32,
    pub direction: AnimDirection,
    /// How many passes it plays before it stops on its last frame; 0 plays it forever.
    pub repeat: u16,
    /// The tag it plays, by its place in the sheet's tags; `NO_TAG` for none.
    pub tag: u16,
    /// Frames entered since it began, the first one being step 0. The frame and the pass
    /// follow from it.
    step: u32,
    /// The steps the last `tick` entered, whose events `events` reports.
    events_from: u32,
    events_to: u32,
    finished: bool,
}

/// World Save DTO for [`AnimDirection`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum AnimDirectionSave {
    Forward,
    Reverse,
    PingPong,
    PingPongReverse,
}

/// World Save DTO for [`Anim`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimSave {
    pub from: u16,
    pub to: u16,
    pub frame: u16,
    pub elapsed_ms: f32,
    pub direction: AnimDirectionSave,
    pub repeat: u16,
    pub tag: u16,
    pub step: u32,
    pub events_from: u32,
    pub events_to: u32,
    pub finished: bool,
}

impl Default for Anim {
    /// Frame 0 alone.
    fn default() -> Self {
        Anim::range(0, 0)
    }
}

impl SpriteSheet {
    /// An animation over the whole sheet.
    pub fn all(&self) -> Anim {
        Anim::range(0, self.frames.len().saturating_sub(1) as u16)
    }

    /// An animation over a tagged range, in the tag's direction, as many times as the tag
    /// repeats. Falls back to the whole sheet if the tag is missing.
    pub fn tag(&self, name: &str) -> Anim {
        match self.tags.iter().position(|t| t.name == name) {
            Some(i) => {
                let mut a = Anim::range(0, 0);
                a.tag = i as u16;
                a.sync(self);
                a
            }
            None => self.all(),
        }
    }

    /// The sprite an animation is currently showing.
    pub fn sprite(&self, anim: &Anim) -> Sprite {
        self.frames.get(anim.frame as usize).copied().unwrap_or(Sprite::MISSING)
    }

    /// The events on a frame: the user data text of its cels.
    pub fn events_on(&self, frame: usize) -> impl Iterator<Item = &str> {
        self.events.iter().filter(move |(f, _)| *f == frame).map(|(_, e)| e.as_str())
    }

    /// Whether any frame or tag has an event, so that one with none costs nothing to watch.
    pub fn has_events(&self) -> bool {
        !self.events.is_empty() || self.tags.iter().any(|t| t.event.is_some())
    }

    /// The slices named `name` (any letter case), in the file's order.
    pub fn slices_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Slice> {
        self.slices.iter().filter(move |s| named(&s.name, name))
    }

    /// The rectangle of the first slice named `name` that is on `frame`, relative to the
    /// pivot. For a name with several slices, use `slices_named`.
    pub fn slice(&self, name: &str, frame: usize) -> Option<Rect> {
        self.slices_named(name).find_map(|s| s.on(frame)).map(|k| k.rect)
    }

    /// The `hitbox` slice on a frame, relative to the pivot: `slice("hitbox", frame)`. `None`
    /// when the file has no such slice or the slice does not exist yet on that frame.
    pub fn hitbox(&self, frame: usize) -> Option<Rect> {
        self.slice("hitbox", frame)
    }

    /// The `hurtbox` slice on a frame, relative to the pivot.
    pub fn hurtbox(&self, frame: usize) -> Option<Rect> {
        self.slice("hurtbox", frame)
    }

    /// The panel made from the first slice named `name` that has nine-slice data.
    pub fn panel(&self, name: &str) -> Option<Panel> {
        self.panels.iter().find(|(n, _)| named(n, name)).map(|(_, p)| *p)
    }

    /// Every sprite the sheet holds: its frames, then the pieces of its panels.
    pub fn sprites(&self) -> impl Iterator<Item = Sprite> + '_ {
        self.frames.iter().copied().chain(self.panels.iter().flat_map(|(_, p)| p.pieces))
    }
}

impl Anim {
    /// An animation from `from` to `to`, forward and forever, on no tag.
    pub fn range(from: u16, to: u16) -> Anim {
        Anim { from, to, frame: from, elapsed_ms: 0.0, direction: AnimDirection::Forward, repeat: 0, tag: NO_TAG, step: 0, events_from: 0, events_to: 0, finished: false }
    }

    /// Whether it has played every pass it repeats and stopped on its last frame. Never for
    /// one that plays forever.
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// Captures animation playback state for a World Save.
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> AnimSave {
        AnimSave {
            from: self.from,
            to: self.to,
            frame: self.frame,
            elapsed_ms: self.elapsed_ms,
            direction: match self.direction {
                AnimDirection::Forward => AnimDirectionSave::Forward,
                AnimDirection::Reverse => AnimDirectionSave::Reverse,
                AnimDirection::PingPong => AnimDirectionSave::PingPong,
                AnimDirection::PingPongReverse => AnimDirectionSave::PingPongReverse,
            },
            repeat: self.repeat,
            tag: self.tag,
            step: self.step,
            events_from: self.events_from,
            events_to: self.events_to,
            finished: self.finished,
        }
    }

    /// Validates an [`AnimSave`] without mutating live state (rule R10).
    #[cfg(feature = "save")]
    pub fn check_save(save: &AnimSave) -> Result<(), String> {
        if !save.elapsed_ms.is_finite() || save.elapsed_ms < 0.0 {
            return Err(format!("world save animation has invalid elapsed_ms {}", save.elapsed_ms));
        }
        Ok(())
    }

    /// Reconstructs an [`Anim`] from a validated [`AnimSave`].
    #[cfg(feature = "save")]
    pub fn from_save(save: &AnimSave) -> Anim {
        let direction = match save.direction {
            AnimDirectionSave::Forward => AnimDirection::Forward,
            AnimDirectionSave::Reverse => AnimDirection::Reverse,
            AnimDirectionSave::PingPong => AnimDirection::PingPong,
            AnimDirectionSave::PingPongReverse => AnimDirection::PingPongReverse,
        };
        Anim {
            from: save.from,
            to: save.to,
            frame: save.frame,
            elapsed_ms: save.elapsed_ms,
            direction,
            repeat: save.repeat,
            tag: save.tag,
            step: save.step,
            events_from: save.events_from,
            events_to: save.events_to,
            finished: save.finished,
        }
    }

    /// Finds its tag again by name after its sheet reloads: `old` are the tag names the sheet
    /// had before, in order, and `sheet` is the sheet now. It carries on at the same step and
    /// time in the tag of the same name, wherever that tag now is. When that name is gone it
    /// plays the sheet's first tag, or frame 0 when the sheet has no tags, and returns the
    /// missing name. One that plays no tag is left as it is. The engine calls this for its
    /// actors' animations; a game calls it for an `Anim` it holds itself.
    pub fn refind_tag<'a>(&mut self, old: &'a [String], sheet: &SpriteSheet) -> Result<(), &'a str> {
        let Some(name) = old.get(self.tag as usize) else { return Ok(()) };
        let found = sheet.tags.iter().position(|t| t.name == *name);
        match found {
            Some(i) => self.tag = i as u16,
            None if sheet.tags.is_empty() => *self = Anim::range(0, 0),
            None => self.tag = 0,
        }
        self.sync(sheet);
        if found.is_some() { Ok(()) } else { Err(name) }
    }

    /// Frames in the range.
    fn len(&self) -> u32 {
        self.to.saturating_sub(self.from) as u32 + 1
    }

    fn ping_pong(&self) -> bool {
        matches!(self.direction, AnimDirection::PingPong | AnimDirection::PingPongReverse)
    }

    /// How many steps a pass after the first takes: in ping-pong the turning frame is not
    /// shown twice.
    fn later_pass(&self) -> u32 {
        if self.ping_pong() { (self.len() - 1).max(1) } else { self.len() }
    }

    /// How many steps there are in all, or `None` for one that plays forever.
    fn steps(&self) -> Option<u32> {
        (self.repeat > 0).then(|| self.len() + (self.repeat as u32 - 1) * self.later_pass())
    }

    /// Whether step `k` begins a pass.
    fn starts_pass(&self, k: u32) -> bool {
        let n = self.len();
        k == 0 || (k >= n && (k - n).is_multiple_of(self.later_pass()))
    }

    /// The frame shown at step `k`.
    fn frame_at(&self, k: u32) -> u16 {
        let n = self.len();
        let up = match self.direction {
            AnimDirection::Forward | AnimDirection::Reverse => k % n,
            _ if n == 1 => 0,
            _ => {
                let off = k % (2 * (n - 1));
                if off < n { off } else { 2 * (n - 1) - off }
            }
        } as u16;
        match self.direction {
            AnimDirection::Forward | AnimDirection::PingPong => self.from + up,
            AnimDirection::Reverse | AnimDirection::PingPongReverse => self.to - up,
        }
    }

    /// Takes the range, direction and repeat count of its tag from the sheet, for a file
    /// saved while it plays. A tag that is gone leaves it as it was.
    fn sync(&mut self, sheet: &SpriteSheet) {
        let Some(t) = sheet.tags.get(self.tag as usize) else { return };
        let (from, to) = (t.from.min(u16::MAX as usize) as u16, t.to.min(u16::MAX as usize) as u16);
        if (from, to, t.direction, t.repeat) == (self.from, self.to, self.direction, self.repeat) {
            return;
        }
        (self.from, self.to, self.direction, self.repeat) = (from, to.max(from), t.direction, t.repeat);
        if let Some(last) = self.steps().map(|s| s - 1)
            && self.step >= last
        {
            self.step = last;
            self.finished = true;
        } else {
            self.finished = false;
        }
        self.events_from = self.events_from.min(self.step + 1);
        self.events_to = self.events_to.min(self.step + 1);
        self.frame = self.frame_at(self.step);
    }

    /// Advances by `dt_ms` milliseconds: in its direction, looping, or stopping on the last
    /// frame of its last pass, which it shows for that frame's whole duration first.
    pub fn tick(&mut self, sheet: &SpriteSheet, dt_ms: f32) {
        self.sync(sheet);
        self.events_from = self.events_to;
        if self.finished {
            return;
        }
        self.elapsed_ms += dt_ms;
        let last = self.steps().map(|s| s - 1);
        loop {
            let dur = sheet.durations_ms.get(self.frame as usize).copied().unwrap_or(100).max(1) as f32;
            if self.elapsed_ms < dur {
                break;
            }
            if Some(self.step) == last {
                self.elapsed_ms = 0.0;
                self.finished = true;
                break;
            }
            self.elapsed_ms -= dur;
            self.step += 1;
            self.frame = self.frame_at(self.step);
        }
        self.events_to = self.step + 1;
        // One that plays forever counts its steps in whole cycles, which leave the frame and
        // the start of each pass where they were, so the count never runs out.
        let cycle = if self.ping_pong() { 2 * self.later_pass() } else { self.len() };
        if last.is_none() && self.events_from >= 2 * cycle {
            self.step -= cycle;
            self.events_from -= cycle;
            self.events_to -= cycle;
        }
    }

    /// The frame events the last `tick` reached, in order: for each frame it entered, the
    /// tag's event when the frame begins a pass, then the frame's own. A frame is reported
    /// each time it is entered, also when one tick skips over it; the frame an animation
    /// starts on is reported by its first tick.
    pub fn events<'a>(&self, sheet: &'a SpriteSheet) -> impl Iterator<Item = &'a str> + use<'a> {
        let a = *self;
        let tag_event = sheet.tags.get(a.tag as usize).and_then(|t| t.event.as_deref());
        (a.events_from..a.events_to).flat_map(move |k| {
            let first = tag_event.filter(|_| a.starts_pass(k));
            first.into_iter().chain(sheet.events_on(a.frame_at(k) as usize))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_sheet() -> SpriteSheet {
        SpriteSheet {
            frames: (0..6).map(Sprite).collect(),
            durations_ms: vec![100; 6],
            tags: vec![
                Tag { name: "forward".into(), from: 0, to: 3, direction: AnimDirection::Forward, repeat: 0, event: None },
                Tag { name: "reverse".into(), from: 0, to: 3, direction: AnimDirection::Reverse, repeat: 0, event: None },
                Tag { name: "pingpong".into(), from: 0, to: 3, direction: AnimDirection::PingPong, repeat: 0, event: None },
                Tag { name: "pingpong_reverse".into(), from: 0, to: 3, direction: AnimDirection::PingPongReverse, repeat: 0, event: None },
                Tag { name: "twice_back".into(), from: 0, to: 3, direction: AnimDirection::PingPong, repeat: 2, event: Some("pass".into()) },
                Tag { name: "once".into(), from: 4, to: 5, direction: AnimDirection::Forward, repeat: 1, event: Some("swing".into()) },
            ],
            size: (16, 16),
            slices: vec![Slice {
                name: "HitBox".into(),
                data: Some("sharp".into()),
                keys: vec![
                    None,
                    Some(SliceKey { rect: Rect { x: 2, y: -4, w: 6, h: 4 }, center: None, pivot: None }),
                ],
            }],
            panels: vec![(
                "Box".into(),
                Panel { pieces: std::array::from_fn(|i| Sprite(10 + i as u16)), columns: [4, 4, 4], rows: [4, 4, 4] },
            )],
            events: vec![(1, "step".into()), (2, "hit".into())],
        }
    }

    #[test]
    fn pivot_and_rect_geometry_behave_consistently() {
        assert_eq!(Pivot::TopLeft.resolve(16, 12), (0, 0));
        assert_eq!(Pivot::Center.resolve(16, 12), (8, 6));
        assert_eq!(Pivot::BottomCenter.resolve(16, 12), (8, 12));
        assert_eq!(Pivot::At(3, 5).resolve(16, 12), (3, 5));

        let r = Rect { x: 2, y: -4, w: 6, h: 4 };
        assert_eq!(r.flipped_x(), Rect { x: -8, y: -4, w: 6, h: 4 });
        assert_eq!(r.at(Vec2::new(10.0, 20.0)), (Vec2::new(12.0, 16.0), Vec2::new(18.0, 20.0)));
    }

    #[test]
    fn anim_directions_and_repeats_play_in_aseprite_order() {
        let sheet = sample_sheet();
        let play = |tag: &str, ticks: usize| -> Vec<u16> {
            let mut a = sheet.tag(tag);
            let mut out = vec![a.frame];
            for _ in 0..ticks {
                a.tick(&sheet, 100.0);
                out.push(a.frame);
            }
            out
        };
        assert_eq!(play("forward", 5), [0, 1, 2, 3, 0, 1]);
        assert_eq!(play("reverse", 5), [3, 2, 1, 0, 3, 2]);
        assert_eq!(play("pingpong", 9), [0, 1, 2, 3, 2, 1, 0, 1, 2, 3]);
        assert_eq!(play("pingpong_reverse", 9), [3, 2, 1, 0, 1, 2, 3, 2, 1, 0]);
        assert_eq!(play("twice_back", 9), [0, 1, 2, 3, 2, 1, 0, 0, 0, 0]);

        let mut once = sheet.tag("once");
        once.tick(&sheet, 100.0);
        assert_eq!((once.frame, once.finished()), (5, false));
        once.tick(&sheet, 100.0);
        assert_eq!((once.frame, once.finished()), (5, true));
        assert_eq!(sheet.sprite(&once), Sprite(5));
    }

    #[test]
    fn anim_events_fire_on_entry_pass_starts_and_sync_on_tag_change() {
        let mut sheet = sample_sheet();
        let mut anim = sheet.tag("once");
        // First tick reports the tag event on frame 4's pass start, and enters frame 5.
        anim.tick(&sheet, 100.0);
        assert_eq!(anim.events(&sheet).collect::<Vec<_>>(), vec!["swing"]);

        // Skipping multiple frames in a single tick still reports every entered frame's events.
        let mut fwd = sheet.tag("forward");
        fwd.tick(&sheet, 550.0); // enters 0,1,2,3,0,1
        assert_eq!(fwd.events(&sheet).collect::<Vec<_>>(), vec!["step", "hit", "step"]);

        // Updating a tag in-place on the sheet (as hot-reload does) updates playing anim on next tick.
        let mut pp = sheet.tag("pingpong");
        sheet.tags[2].direction = AnimDirection::Reverse;
        pp.tick(&sheet, 100.0);
        assert_eq!(pp.direction, AnimDirection::Reverse);
        assert_eq!(pp.frame, 2);
    }

    #[test]
    fn sheet_slice_and_panel_lookups_are_case_insensitive() {
        let sheet = sample_sheet();
        assert_eq!(sheet.hitbox(0), None);
        assert_eq!(sheet.hitbox(1), Some(Rect { x: 2, y: -4, w: 6, h: 4 }));
        assert_eq!(sheet.hurtbox(1), None);
        assert_eq!(sheet.panel("box").unwrap().pieces[0], Sprite(10));
    }

    #[test]
    fn a_held_anim_finds_its_tag_again_by_name_on_a_reloaded_sheet() {
        let old = sample_sheet();
        let names: Vec<String> = old.tags.iter().map(|t| t.name.clone()).collect();
        let mut anim = old.tag("once");
        anim.tick(&old, 100.0);
        assert_eq!(anim.frame, 5);

        // `once` moved to the front: same step, now at its new place.
        let mut moved = old.clone();
        moved.tags.rotate_right(1);
        assert_eq!(anim.refind_tag(&names, &moved), Ok(()));
        assert_eq!((anim.tag, anim.frame), (0, 5));

        // Gone: the first tag, at the same step; on a sheet with no tags, frame 0.
        let moved_names: Vec<String> = moved.tags.iter().map(|t| t.name.clone()).collect();
        let mut gone = moved.clone();
        gone.tags.remove(0);
        let mut on_gone = anim;
        assert_eq!(on_gone.refind_tag(&moved_names, &gone), Err("once"));
        assert_eq!((on_gone.tag, on_gone.frame), (0, 1), "step 1 of `forward`");
        let bare = SpriteSheet { tags: vec![], ..old.clone() };
        assert_eq!(anim.refind_tag(&moved_names, &bare), Err("once"));
        assert_eq!((anim.tag, anim.frame, anim.from, anim.to), (NO_TAG, 0, 0, 0));

        // One on no tag is left alone.
        let mut range = Anim::range(2, 4);
        assert_eq!(range.refind_tag(&names, &moved), Ok(()));
        assert_eq!((range.tag, range.from, range.to), (NO_TAG, 2, 4));
    }
}
