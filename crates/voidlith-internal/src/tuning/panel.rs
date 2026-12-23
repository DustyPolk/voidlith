use super::Tuning;
#[cfg(feature = "sim-actors")]
use super::inspect::{Inspected, VarsView};
use super::visit::{Visitor, World, visit_settings, visit_tune};
#[cfg(feature = "sim-actors")]
use crate::actors::{Actor, ActorId};
use crate::assets::Assets;
use crate::sim_state::{ActorsSlot, WorldSlot};
use crate::color::Color;
use crate::engine::{Engine, Game};
#[cfg(all(feature = "foresight", feature = "rewind"))]
use crate::foresight::{Pin, PinRefusal};
use crate::gfx::Settings;
use crate::gfx::font::FontId;
use crate::gfx::frame::{Frame, StackStr};
use crate::input::{Glance, Input, Key, MouseButton, PadButton, Press};
use glam::Vec2;
#[cfg(feature = "tiled")]
use super::objects::{Objects, Pointer};
#[cfg(feature = "aseprite")]
use super::sheets::Sheets;
use std::fmt::{self, Write};
use std::ops::RangeInclusive;

/// The keys that open and close the tuning panel. Read once per displayed frame from the
/// presses since the frame before, so they work while the game is paused and a tap between
/// two frames counts; they reach the game too, as the time controls' keys do.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TuneKeys {
    pub open: Key,
    /// Pad buttons that open and close it when held together.
    pub pad: Option<[PadButton; 2]>,
}

impl Default for TuneKeys {
    fn default() -> Self {
        TuneKeys { open: Key::F3, pad: Some([PadButton::Select, PadButton::Start]) }
    }
}

/// The side of the window the tuning panel stands on.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum TuneSide {
    #[default]
    Right,
    Left,
}

/// A tab of the tuning panel, chosen in the row of tabs at its top: what the panel shows under
/// that row. The choice is kept while the panel is closed and opened again.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum TuneTab {
    /// The save row, the side switch, the actor inspector, the engine's settings and the game's
    /// tuned values.
    #[default]
    Tuning,
    /// The Object Editor (SPEC 18.7).
    #[cfg(feature = "tiled")]
    Objects,
    /// The Sheet Editor (SPEC 18.8).
    #[cfg(feature = "aseprite")]
    Sheets,
}

impl TuneTab {
    /// Every tab, in the order of the tab row.
    const ALL: &[TuneTab] = &[
        TuneTab::Tuning,
        #[cfg(feature = "tiled")]
        TuneTab::Objects,
        #[cfg(feature = "aseprite")]
        TuneTab::Sheets,
    ];

    /// The name the tab row shows.
    fn name(self) -> &'static str {
        match self {
            TuneTab::Tuning => "tuning",
            #[cfg(feature = "tiled")]
            TuneTab::Objects => "objects",
            #[cfg(feature = "aseprite")]
            TuneTab::Sheets => "sheets",
        }
    }

    /// The widget key of the tab's button (`Engine::tune_widget_rect`).
    fn key(self) -> &'static str {
        match self {
            TuneTab::Tuning => "tab.tuning",
            #[cfg(feature = "tiled")]
            TuneTab::Objects => "tab.objects",
            #[cfg(feature = "aseprite")]
            TuneTab::Sheets => "tab.sheets",
        }
    }
}

const TABS: usize = TuneTab::ALL.len();

/// A rectangle in window pixels.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct WidgetRect {
    pub min: Vec2,
    pub size: Vec2,
}

impl WidgetRect {
    pub fn centre(self) -> Vec2 {
        self.min + self.size * 0.5
    }

    pub fn contains(self, p: Vec2) -> bool {
        p.cmpge(self.min).all() && p.cmplt(self.min + self.size).all()
    }
}

const WIDTH: f32 = 192.0;
const ROW: f32 = 10.0;
const MARGIN: f32 = 4.0;
const LABEL: f32 = 88.0;
const INDENT: f32 = 4.0;
const GLYPH: f32 = crate::gfx::font::SMALL_CELL.1 as f32;
const WHEEL_ROWS: f32 = 3.0;
const CLICK_SLOP: f32 = 2.0;
const FINE: f32 = 0.1;
const MAX_UNFOLDED: usize = 64;
const MAX_RECTS: usize = 256;

const PANEL: [u8; 3] = [22, 24, 32];
const HEADING: [u8; 3] = [46, 52, 74];
const HEADING_HOVER: [u8; 3] = [62, 70, 98];
pub(super) const TITLE: [u8; 3] = [250, 214, 120];
const TEXT: [u8; 3] = [236, 238, 244];
pub(super) const LABEL_TEXT: [u8; 3] = [178, 184, 202];
pub(super) const SHOWN: [u8; 3] = [140, 200, 160];
const BAR: [u8; 3] = [36, 40, 54];
const BAR_HOVER: [u8; 3] = [48, 54, 72];
const FILL: [u8; 3] = [58, 96, 156];
const FILL_ACTIVE: [u8; 3] = [92, 142, 214];
const TYPING: [u8; 3] = [72, 62, 24];
const TYPED: [u8; 3] = [255, 232, 128];
const SELECTED: [u8; 3] = [120, 98, 30];
const ON: [u8; 3] = [92, 168, 112];
const SCROLL: [u8; 3] = [86, 92, 116];
pub(super) const MESSAGE: [u8; 3] = [255, 150, 120];
const SAVED_FRAMES: u16 = 90;
/// Rows kept under the pin's control while a film is pinned.
#[cfg(all(feature = "foresight", feature = "rewind"))]
const PINNED_ROWS: f32 = 5.0;

pub(super) fn rgb([r, g, b]: [u8; 3]) -> Color {
    Color::rgb8(r, g, b)
}

const FNV_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// A widget's id: the FNV hash of its key, or of its section's prefix and its key, which is the
/// hash of the two joined (`actor.` and `light_radius` give the id of `actor.light_radius`).
pub(super) fn widget_id(key: &str) -> u64 {
    widget_id_on(FNV_BASIS, key)
}

fn widget_id_on(mut hash: u64, more: &str) -> u64 {
    for b in more.bytes() {
        hash = (hash ^ b as u64).wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// What a slider's bar spans: a range it keeps to and draws as a share, or nothing, with the
/// change a unit of drag makes.
#[derive(Copy, Clone)]
enum Scale {
    Range(f32, f32),
    Free(f32),
}

impl Scale {
    fn clamp(self, v: f32) -> f32 {
        match self {
            Scale::Range(lo, hi) => v.clamp(lo, hi),
            Scale::Free(_) => v,
        }
    }
}

fn decimals(span: f32) -> usize {
    (2.0 - span.max(1e-6).log10().floor()).clamp(0.0, 4.0) as usize
}

pub(crate) struct Values {
    pub settings: Settings,
    pub world: World,
    pub debug_speed: f32,
    pub tick: u64,
    #[cfg(feature = "sim-actors")]
    pub inspected: Option<Inspected>,
    /// The pointer in the world, for the Object Editor's tab.
    #[cfg(feature = "tiled")]
    pub pointer: Pointer,
    /// What the pin of Foresight's film can do now (SPEC 6), and its key. `None` in a game
    /// that never asked for a film: its panel has no such row.
    #[cfg(all(feature = "foresight", feature = "rewind"))]
    pub pin: Option<(Pin, Option<Key>)>,
}

/// What a frame of the panel changed: which kind of value moved this frame. The game's tuned
/// values are not in it; the panel edits them in place.
#[derive(Copy, Clone, Debug, Default)]
pub(crate) struct Outcome {
    pub settings: bool,
    pub world: bool,
    pub actor: bool,
    pub var: bool,
    /// The Save row was clicked.
    pub save: bool,
    /// The pin's control was clicked.
    #[cfg(all(feature = "foresight", feature = "rewind"))]
    pub pin: bool,
}

impl Outcome {
    fn state(self) -> bool {
        self.world || self.actor || self.var
    }
}

/// Which kind of value the widgets being drawn edit, and so what an edit marks in `Outcome`.
#[derive(Copy, Clone, PartialEq, Eq)]
pub(super) enum Domain {
    Settings,
    World,
    #[cfg_attr(not(feature = "sim-actors"), allow(dead_code))]
    Actor,
    #[cfg_attr(not(feature = "lua"), allow(dead_code))]
    Var,
    /// A property of the Object Editor's picked object, which its tab writes itself.
    #[cfg_attr(not(feature = "tiled"), allow(dead_code))]
    Object,
    /// A sheet's grid or tag in the Sheet Editor's tab, which the tab writes itself.
    #[cfg_attr(not(feature = "aseprite"), allow(dead_code))]
    Sheet,
}

fn visit_values(values: &mut Values, tuning: Option<&mut Tuning>, v: &mut dyn Visitor) {
    if let Some(tuning) = tuning {
        visit_tune(tuning, v);
    }
    visit_settings(&mut values.settings, &mut values.world, v);
    let (debug_speed, tick) = (&mut values.debug_speed, values.tick);
    #[cfg(not(feature = "rewind"))]
    let _ = debug_speed;
    v.group("debug", &mut |v| {
        #[cfg(feature = "rewind")]
        v.number("debug_speed", debug_speed, 0.01..=1.0);
        v.show("tick", format_args!("{tick}"));
    });
}

pub(super) enum Active {
    None,
    Drag { id: u64, unrounded: f32, per_px: f32, from_x: f32, last_x: f32, moved: bool },
    Typing { id: u64, text: StackStr<24>, untouched: bool },
    /// The selected actor follows the mouse, while paused: `last` is where the mouse was in
    /// the world at the last frame of the move. Moved and ended by `move_selected`, not by the
    /// widgets.
    #[cfg(feature = "sim-actors")]
    Move { last: Vec2 },
}

pub(crate) struct Panel {
    pub(crate) open: bool,
    pub(crate) keys: Option<TuneKeys>,
    pub(crate) side: TuneSide,
    pub(crate) tab: TuneTab,
    rect: WidgetRect,
    /// How far each tab is scrolled, and how tall its rows were in the last frame it was drawn.
    scroll: [f32; TABS],
    content_height: [f32; TABS],
    unfolded: [u64; MAX_UNFOLDED],
    unfolded_len: usize,
    pub(super) active: Active,
    active_seen: bool,
    pending_typed: Option<(u64, f32)>,
    state_pending: bool,
    pub(super) glance: Glance,
    rects: [(u64, WidgetRect); MAX_RECTS],
    rects_len: usize,
    /// The actor the inspector shows, picked by a click in the world.
    #[cfg(feature = "sim-actors")]
    selected: Option<ActorId>,
    /// Its Lua side, read again only when the selection or the tick changes.
    #[cfg(feature = "sim-actors")]
    vars: VarsView,
    #[cfg(feature = "sim-actors")]
    vars_at: Option<(ActorId, u64)>,
    /// Frames the Save row still says it saved.
    saved_for: u16,
    /// The key that pins and unpins Foresight's film (`Engine::set_foresight_pin_key`).
    #[cfg(all(feature = "foresight", feature = "rewind"))]
    pub(crate) pin_key: Option<Key>,
    /// The Object Editor's tab: what it picked and the drag.
    #[cfg(feature = "tiled")]
    pub(super) objects: Objects,
    /// The Sheet Editor's tab: the chosen sheet and tag, and what plays.
    #[cfg(feature = "aseprite")]
    pub(super) sheets: Sheets,
}

impl Panel {
    pub(crate) fn new() -> Panel {
        Panel {
            open: false,
            keys: Some(TuneKeys::default()),
            side: TuneSide::default(),
            tab: TuneTab::default(),
            rect: WidgetRect::default(),
            scroll: [0.0; TABS],
            content_height: [0.0; TABS],
            unfolded: [0; MAX_UNFOLDED],
            unfolded_len: 0,
            active: Active::None,
            active_seen: false,
            pending_typed: None,
            state_pending: false,
            glance: Glance::default(),
            rects: [(0, WidgetRect::default()); MAX_RECTS],
            rects_len: 0,
            #[cfg(feature = "sim-actors")]
            selected: None,
            #[cfg(feature = "sim-actors")]
            vars: VarsView::default(),
            #[cfg(feature = "sim-actors")]
            vars_at: None,
            saved_for: 0,
            #[cfg(all(feature = "foresight", feature = "rewind"))]
            pin_key: Some(Key::F2),
            #[cfg(feature = "tiled")]
            objects: Objects::default(),
            #[cfg(feature = "aseprite")]
            sheets: Sheets::default(),
        }
    }

    #[cfg(feature = "sim-actors")]
    fn select(&mut self, id: Option<ActorId>) {
        if self.selected != id {
            self.selected = id;
            self.vars_at = None;
        }
    }

    pub(crate) fn set_open(&mut self, open: bool) {
        self.open = open;
        self.active = Active::None;
        self.pending_typed = None;
        self.glance = Glance::default();
        #[cfg(feature = "tiled")]
        self.objects.cancel();
        #[cfg(feature = "aseprite")]
        self.sheets.cancel();
        if !open {
            self.rect = WidgetRect::default();
            self.rects_len = 0;
        }
    }

    /// Takes this frame's input before any tick. A left press in the world picks the actor
    /// under it (`pick` gives its id and the world point pressed): a hit is selected and kept
    /// from the game, and while `paused` starts a move; a miss clears the selection and is the
    /// game's. On the Object Editor's and the Sheet Editor's tabs every press in the world is
    /// the panel's, and a left one is kept for the tab, not used to pick an actor.
    #[cfg(feature = "sim-actors")]
    pub(crate) fn capture_before_tick(&mut self, input: &mut Input, pick: impl Fn(Vec2) -> Option<(ActorId, Vec2)>, paused: bool) {
        let was_open = self.open;
        self.hotkey(input);
        if !was_open {
            if self.open || !input.nothing_withheld() {
                input.flush_for_panel();
            }
            return;
        }
        let (rect, typing, open, world_tab, keys) = (self.rect, self.typing(), self.open, self.takes_world_presses(), self.tab_keys());
        let (mut picked, mut pressed) = (None, None);
        self.glance = input.take_for_panel(|press, mouse| {
            open && match press {
                Press::Mouse { left } if world_tab && !rect.contains(mouse) => take_world_press(&mut pressed, left, mouse),
                Press::Mouse { left } if !rect.contains(mouse) => {
                    picked = left.then(|| pick(mouse));
                    picked.flatten().is_some()
                }
                Press::Mouse { .. } => true,
                Press::Key(key) => typing || keys.contains(&key),
                Press::Pad => false,
            }
        });
        if open && typing {
            input.withhold_text();
        }
        self.press_on_tab(pressed);
        if let Some(hit) = picked {
            self.select(hit.map(|(id, _)| id));
            if let Some((_, at)) = hit.filter(|_| paused) {
                self.active = Active::Move { last: at };
            }
        }
    }

    #[cfg(not(feature = "sim-actors"))]
    pub(crate) fn capture_before_tick(&mut self, input: &mut Input) {
        let was_open = self.open;
        self.hotkey(input);
        if !was_open {
            if self.open || !input.nothing_withheld() {
                input.flush_for_panel();
            }
            return;
        }
        let (rect, typing, open, world_tab, keys) = (self.rect, self.typing(), self.open, self.takes_world_presses(), self.tab_keys());
        let mut pressed = None;
        self.glance = input.take_for_panel(|press, mouse| {
            open && match press {
                Press::Mouse { left } if world_tab && !rect.contains(mouse) => take_world_press(&mut pressed, left, mouse),
                Press::Mouse { .. } => rect.contains(mouse),
                Press::Key(key) => typing || keys.contains(&key),
                Press::Pad => false,
            }
        });
        if open && typing {
            input.withhold_text();
        }
        self.press_on_tab(pressed);
    }

    /// Keeps a left press in the world, in window pixels, for the tab shown.
    fn press_on_tab(&mut self, pressed: Option<Vec2>) {
        let Some(at) = pressed else { return };
        match self.tab {
            #[cfg(feature = "tiled")]
            TuneTab::Objects => self.objects.press = Some(at),
            #[cfg(feature = "aseprite")]
            TuneTab::Sheets => self.sheets.press = Some(at),
            _ => {
                let _ = at;
            }
        }
    }

    /// True while the panel shows a tab that works in the world, the Object Editor's or the
    /// Sheet Editor's, so that every press in the world is the tab's. Each tab says so here,
    /// with no default, so a new tab chooses.
    fn takes_world_presses(&self) -> bool {
        self.open
            && match self.tab {
                TuneTab::Tuning => false,
                #[cfg(feature = "tiled")]
                TuneTab::Objects => true,
                #[cfg(feature = "aseprite")]
                TuneTab::Sheets => true,
            }
    }

    /// True while text is typed into the panel: a number, or a name on the shown tab. Every
    /// key is the panel's then.
    fn typing(&self) -> bool {
        #[cfg(feature = "aseprite")]
        if self.open && self.tab == TuneTab::Sheets && self.sheets.typing() {
            return true;
        }
        matches!(self.active, Active::Typing { .. })
    }

    /// The keys the panel withholds from the game now, besides those it takes while a number
    /// is typed: the shown tab's own.
    fn tab_keys(&self) -> &'static [Key] {
        match self.tab {
            _ if !self.open => &[],
            #[cfg(feature = "tiled")]
            TuneTab::Objects => &super::objects::KEYS,
            #[cfg(feature = "aseprite")]
            TuneTab::Sheets => &super::sheets::KEYS,
            _ => &[],
        }
    }

    fn hotkey(&mut self, input: &Input) {
        let Some(keys) = self.keys else { return };
        let pad = keys.pad.is_some_and(|[a, b]| input.frame_down(a) && input.frame_down(b) && (input.frame_pressed(a) || input.frame_pressed(b)));
        if input.frame_pressed(keys.open) || pad {
            self.set_open(!self.open);
        }
    }

    pub(crate) fn rect_of(&self, id: u64) -> Option<WidgetRect> {
        self.rects[..self.rects_len].iter().find(|r| r.0 == id).map(|r| r.1)
    }

    fn unfolded(&self, id: u64) -> bool {
        self.unfolded[..self.unfolded_len].contains(&id)
    }

    fn toggle(&mut self, id: u64) {
        if let Some(i) = self.unfolded[..self.unfolded_len].iter().position(|&u| u == id) {
            self.unfolded_len -= 1;
            self.unfolded[i] = self.unfolded[self.unfolded_len];
        } else if self.unfolded_len < MAX_UNFOLDED {
            self.unfolded[self.unfolded_len] = id;
            self.unfolded_len += 1;
        }
    }

    pub(crate) fn edit(&mut self, frame: &mut Frame, font: FontId, values: &mut Values, actors: &ActorsSlot, world: &WorldSlot, assets: &Assets) -> Outcome {
        #[cfg(not(feature = "sim-actors"))]
        let _ = actors;
        #[cfg(not(feature = "aseprite"))]
        let _ = assets;
        #[cfg(feature = "aseprite")]
        let mut sheets = if self.tab == TuneTab::Sheets {
            let free = self.beside(frame);
            self.sheets.step(assets, &self.glance, free, matches!(self.active, Active::Typing { .. }));
            self.sheets.draw(frame, assets, free);
            // Out of the panel while its rows are drawn, as the Object Editor's tab is.
            Some(std::mem::take(&mut self.sheets))
        } else {
            None
        };
        #[cfg(not(feature = "tiled"))]
        let _ = world;
        #[cfg(feature = "tiled")]
        let mut objects = if self.tab == TuneTab::Objects {
            self.objects.step(world, values.pointer, &self.glance, matches!(self.active, Active::Typing { .. }));
            self.objects.draw(frame, font, world);
            // Out of the panel while its rows are drawn, which read it; moving it allocates nothing.
            Some(std::mem::take(&mut self.objects))
        } else {
            None
        };
        #[cfg(feature = "sim-actors")]
        if let Some(sel) = values.inspected.as_ref().filter(|_| self.tab == TuneTab::Tuning) {
            let a = &sel.actor;
            let (min, max) = Actor { pos: a.prev.lerp(a.pos, frame.alpha()), ..*a }.bounds();
            frame.debug_box(min, max, rgb(TITLE));
        }
        let mut tuning = frame.take_tuning();
        let outcome = self.run(frame, font, |ui| {
            #[cfg(feature = "tiled")]
            if let Some(objects) = &mut objects {
                ui.objects_tab(world, objects);
                return;
            }
            #[cfg(feature = "aseprite")]
            if let Some(sheets) = &mut sheets {
                ui.sheets_tab(assets, sheets);
                return;
            }
            ui.save_row(tuning.as_deref().and_then(|t| t.file_name()));
            ui.side_row();
            #[cfg(all(feature = "foresight", feature = "rewind"))]
            if let Some((pin, key)) = values.pin {
                ui.pin_row(pin, key);
            }
            #[cfg(feature = "sim-actors")]
            if let Some(sel) = &mut values.inspected {
                ui.inspector(sel, actors);
            }
            visit_values(values, tuning.as_deref_mut(), ui);
            if let Some(t) = tuning.as_deref() {
                ui.footer(t);
            }
        });
        #[cfg(feature = "tiled")]
        if let Some(objects) = objects {
            self.objects = objects;
        }
        #[cfg(feature = "aseprite")]
        if let Some(sheets) = sheets {
            self.sheets = sheets;
        }
        outcome
    }

    /// The part of the window beside the panel, in window pixels, as `run` lays the panel out.
    #[cfg_attr(not(feature = "aseprite"), allow(dead_code))]
    fn beside(&self, frame: &Frame) -> WidgetRect {
        let window = frame.window_size().as_vec2();
        let width = (WIDTH * frame.debug_scale() as f32).min(window.x);
        let x = if self.side == TuneSide::Left { width } else { 0.0 };
        WidgetRect { min: Vec2::new(x, 0.0), size: Vec2::new(window.x - width, window.y) }
    }

    /// Is a state edit finished, so that it is time to record it? It is when its gesture
    /// ended, or the panel closed under it.
    fn take_commit(&mut self) -> bool {
        let due = self.state_pending && matches!(self.active, Active::None);
        self.state_pending &= !due;
        due
    }

    /// Draws the panel: the tab row, fixed at the top, then `visit`'s rows for the chosen tab
    /// (`Panel::tab`, read by `visit`), which scroll under it.
    fn run(&mut self, frame: &mut Frame, font: FontId, visit: impl FnOnce(&mut Ui)) -> Outcome {
        let s = frame.debug_scale() as f32;
        let window = frame.window_size().as_vec2();
        let width = (WIDTH * s).min(window.x);
        let x = if self.side == TuneSide::Left { 0.0 } else { window.x - width };
        let rect = WidgetRect { min: Vec2::new(x, 0.0), size: Vec2::new(width, window.y) };
        self.rect = rect;
        self.type_keys();
        self.rects_len = 0;
        self.active_seen = false;
        self.saved_for = self.saved_for.saturating_sub(1);
        frame.debug_rect(rect.min, rect.size, rgb(PANEL));
        let mut ui = Ui { p: self, frame, font, unit: s, rect, y: rect.min.y + MARGIN * s, indent: 0.0, salt: FNV_BASIS, domain: Domain::Settings, changed: Outcome::default() };
        ui.tab_row();
        let body = WidgetRect { min: Vec2::new(x, ui.y), size: Vec2::new(width, (window.y - ui.y).max(0.0)) };
        let tab = ui.p.tab as usize;
        let (scroll, height) = (&mut ui.p.scroll[tab], ui.p.content_height[tab]);
        if ui.p.glance.mouse.is_some_and(|m| rect.contains(m)) {
            *scroll -= ui.p.glance.wheel * WHEEL_ROWS * ROW * s;
        }
        *scroll = scroll.clamp(0.0, (height - body.size.y).max(0.0));
        let top = body.min.y - *scroll;
        (ui.rect, ui.y) = (body, top);
        visit(&mut ui);
        let (bottom, changed) = (ui.y, ui.changed);
        let (scroll, height) = (self.scroll[tab], bottom - top + MARGIN * s);
        self.content_height[tab] = height;
        if height > body.size.y {
            let h = body.size.y * body.size.y / height;
            let y = body.min.y + scroll / height * body.size.y;
            let edge = if self.side == TuneSide::Left { rect.min.x } else { rect.min.x + rect.size.x - s };
            frame.debug_rect(Vec2::new(edge, y), Vec2::new(s, h), rgb(SCROLL));
        }
        #[cfg(feature = "sim-actors")]
        let moving = matches!(self.active, Active::Move { .. });
        #[cfg(not(feature = "sim-actors"))]
        let moving = false;
        if !self.active_seen && !moving {
            self.active = Active::None;
        }
        self.pending_typed = None;
        self.state_pending |= changed.state();
        changed
    }

    fn type_keys(&mut self) {
        let Active::Typing { id, .. } = self.active else { return };
        let on_it = self.glance.mouse.zip(self.rect_of(id)).is_some_and(|(m, r)| r.contains(m));
        let g = &self.glance;
        let Active::Typing { text, untouched, .. } = &mut self.active else { return };
        let backspace = g.pressed(Key::Backspace);
        let mut typed = g.typed.as_str().chars().filter(|c| c.is_ascii_digit() || ".-+eE".contains(*c)).peekable();
        if *untouched && (backspace || typed.peek().is_some()) {
            (*text, *untouched) = (StackStr::new(), false);
        }
        for c in typed {
            text.push(c);
        }
        if backspace {
            text.pop();
        }
        let end = if g.pressed(Key::Escape) {
            Some(None)
        } else if g.pressed(Key::Enter) || g.pressed(MouseButton::Left) && !on_it {
            Some(text.as_str().parse::<f32>().ok().filter(|v| v.is_finite() && !*untouched))
        } else {
            None
        };
        if let Some(typed) = end {
            self.pending_typed = typed.map(|v| (id, v));
            self.active = Active::None;
        }
    }
}

pub(super) struct Ui<'a, 'f> {
    p: &'a mut Panel,
    frame: &'a mut Frame<'f>,
    font: FontId,
    /// Window pixels per panel unit.
    pub(super) unit: f32,
    rect: WidgetRect,
    pub(super) y: f32,
    indent: f32,
    /// The hash of the section's prefix, which widget ids go on from (`widget_id`).
    pub(super) salt: u64,
    pub(super) domain: Domain,
    changed: Outcome,
}

/// A press in the world while the Object Editor's tab is shown, which the panel takes: the
/// first left one this frame is kept in `pressed`, at `at` in the window.
fn take_world_press(pressed: &mut Option<Vec2>, left: bool, at: Vec2) -> bool {
    *pressed = pressed.or(left.then_some(at));
    true
}

impl Ui<'_, '_> {
    fn id(&self, key: &str) -> u64 {
        widget_id_on(self.salt, key)
    }

    fn next_row(&mut self) -> Option<f32> {
        let (y, h) = (self.y, ROW * self.unit);
        self.y += h;
        (y >= self.rect.min.y && y + h <= self.rect.min.y + self.rect.size.y).then_some(y)
    }

    fn text(&mut self, x: f32, y: f32, text: &str, colour: [u8; 3]) -> f32 {
        let at = Vec2::new(x, y + (ROW - GLYPH) * 0.5 * self.unit).round();
        self.frame.debug_text(self.font, at, text, rgb(colour))
    }

    fn rect(&mut self, r: WidgetRect, colour: [u8; 3]) {
        self.frame.debug_rect(r.min, r.size, rgb(colour));
    }

    fn labelled(&mut self, label: &str) -> Option<WidgetRect> {
        let y = self.next_row()?;
        let (s, left) = (self.unit, self.rect.min.x);
        self.text(left + (MARGIN + self.indent) * s, y, label, LABEL_TEXT);
        let x = left + (MARGIN + LABEL) * s;
        let right = left + self.rect.size.x - MARGIN * s;
        Some(WidgetRect { min: Vec2::new(x, y + s), size: Vec2::new(right - x, (ROW - 2.0) * s) })
    }

    fn touch(&mut self) {
        let c = &mut self.changed;
        match self.domain {
            Domain::Settings => c.settings = true,
            Domain::World => c.world = true,
            Domain::Actor => c.actor = true,
            Domain::Var => c.var = true,
            Domain::Object | Domain::Sheet => {}
        }
    }

    fn record(&mut self, id: u64, r: WidgetRect) {
        let p = &mut *self.p;
        if p.rects_len < MAX_RECTS {
            p.rects[p.rects_len] = (id, r);
            p.rects_len += 1;
        }
    }

    fn hovered(&self, r: WidgetRect) -> bool {
        matches!(self.p.active, Active::None) && self.p.glance.mouse.is_some_and(|m| r.contains(m))
    }

    fn clicked(&self, r: WidgetRect) -> Option<Vec2> {
        self.p.glance.mouse.filter(|&m| self.hovered(r) && self.p.glance.pressed(MouseButton::Left) && r.contains(m))
    }

    pub(super) fn title(&mut self, text: &str) {
        if let Some(y) = self.next_row() {
            self.text(self.rect.min.x + MARGIN * self.unit, y, text, TITLE);
        }
    }

    /// The row of tabs, one button each across the panel. A click on one chooses it.
    fn tab_row(&mut self) {
        let Some(y) = self.next_row() else { return };
        let (s, left) = (self.unit, self.rect.min.x);
        let width = (self.rect.size.x - 2.0 * MARGIN * s) / TABS as f32;
        for (i, &tab) in TuneTab::ALL.iter().enumerate() {
            let r = WidgetRect { min: Vec2::new(left + MARGIN * s + i as f32 * width, y), size: Vec2::new(width - s, (ROW - 1.0) * s) };
            self.record(widget_id(tab.key()), r);
            if self.clicked(r).is_some() {
                self.p.tab = tab;
            }
            let chosen = self.p.tab == tab;
            self.rect(r, if chosen { HEADING } else if self.hovered(r) { BAR_HOVER } else { BAR });
            let w = self.frame.debug_text_ink_width(self.font, tab.name());
            self.text(r.centre().x - w * 0.5, y, tab.name(), if chosen { TITLE } else { LABEL_TEXT });
        }
    }

    /// The Save row: a button for the file the game loaded, drawn dim when it loaded none.
    fn save_row(&mut self, file: Option<&str>) {
        let Some(y) = self.next_row() else { return };
        let (s, left) = (self.unit, self.rect.min.x);
        let r = WidgetRect { min: Vec2::new(left + MARGIN * s, y), size: Vec2::new(self.rect.size.x - 2.0 * MARGIN * s, (ROW - 1.0) * s) };
        self.record(widget_id("save"), r);
        let hover = file.is_some() && self.hovered(r);
        if file.is_some() && self.clicked(r).is_some() {
            self.changed.save = true;
        }
        self.rect(r, if file.is_none() { BAR } else if hover { FILL_ACTIVE } else { FILL });
        self.text(r.min.x + 2.0 * s, y, "save", if file.is_some() { TEXT } else { LABEL_TEXT });
        let note = match file {
            _ if self.p.saved_for > 0 => "saved",
            Some(name) => name,
            None => "no file loaded",
        };
        let w = self.frame.debug_text_ink_width(self.font, note);
        self.text(r.min.x + r.size.x - 2.0 * s - w, y, note, if self.p.saved_for > 0 { SHOWN } else { LABEL_TEXT });
    }

    /// The pin of Foresight's film (SPEC 6): a button that pins and unpins, drawn dim while
    /// it cannot pin, and under it what it does, why it cannot, or what the game finds at
    /// the unpin.
    #[cfg(all(feature = "foresight", feature = "rewind"))]
    fn pin_row(&mut self, pin: Pin, key: Option<Key>) {
        use crate::foresight::pin::{PINNED, READY};
        if let Some(area) = self.labelled("foresight") {
            self.record(widget_id("foresight.pin"), area);
            let can = !matches!(pin, Pin::Refused(_));
            let hover = can && self.hovered(area);
            if can && self.clicked(area).is_some() {
                self.changed.pin = true;
            }
            let pinned = matches!(pin, Pin::Pinned(_));
            self.rect(area, if pinned { ON } else if !can { BAR } else if hover { FILL_ACTIVE } else { FILL });
            let mut label = StackStr::<24>::new();
            let _ = write!(label, "{}", if pinned { "unpin" } else { "pin the film" });
            if let Some(key) = key {
                let _ = write!(label, " ({key:?})");
            }
            let w = self.frame.debug_text_ink_width(self.font, label.as_str());
            self.text(area.centre().x - w * 0.5, area.min.y - self.unit, label.as_str(), if can { TEXT } else { LABEL_TEXT });
        }
        let top = self.y;
        match pin {
            Pin::Ready => self.wrapped(READY.split(' '), LABEL_TEXT),
            Pin::Refused(why) => self.wrapped(why.why().split(' '), if why == PinRefusal::NoFilm { LABEL_TEXT } else { MESSAGE }),
            Pin::Pinned(waits) => {
                self.wrapped(PINNED.split(' '), SHOWN);
                if let Some(note) = waits.note() {
                    self.wrapped(note.split(' '), MESSAGE);
                }
                // Room for both, whether or not anything waits: the rows under them stay
                // where they are when a button is let go on the way to one of them.
                self.y = self.y.max(top + PINNED_ROWS * ROW * self.unit);
            }
        }
        let note = WidgetRect { min: Vec2::new(self.rect.min.x, top), size: Vec2::new(self.rect.size.x, self.y - top) };
        self.record(widget_id("foresight.note"), note);
        self.y += 2.0 * self.unit;
    }

    /// The rows under the values: what went wrong with the tuned values and the file, and the
    /// names in the file that nothing claimed.
    fn footer(&mut self, tuning: &Tuning) {
        let mut unused = tuning.unused_names().peekable();
        if tuning.errors().is_empty() && unused.peek().is_none() {
            return;
        }
        self.y += ROW * self.unit;
        if !tuning.errors().is_empty() {
            self.title("messages");
            for message in tuning.errors() {
                self.wrapped(message.split(' '), MESSAGE);
            }
        }
        if unused.peek().is_some() {
            self.title("unused names");
            self.wrapped(unused, LABEL_TEXT);
        }
    }

    /// Words laid out in rows as wide as the panel, a row to a line.
    pub(super) fn wrapped<'w>(&mut self, words: impl Iterator<Item = &'w str>, colour: [u8; 3]) {
        let limit = self.rect.size.x - 2.0 * MARGIN * self.unit;
        let mut line = StackStr::<96>::new();
        for word in words {
            let mut joined = StackStr::<96>::new();
            let _ = write!(joined, "{} {word}", line.as_str());
            let fits = joined.as_str().len() < 96 && self.frame.debug_text_ink_width(self.font, joined.as_str()) <= limit;
            if fits || line.as_str().is_empty() {
                let _ = write!(line, "{}{word}", if line.as_str().is_empty() { "" } else { " " });
            } else {
                self.row_of(line.as_str(), colour);
                line = StackStr::new();
                let _ = write!(line, "{word}");
            }
        }
        if !line.as_str().is_empty() {
            self.row_of(line.as_str(), colour);
        }
    }

    fn row_of(&mut self, text: &str, colour: [u8; 3]) {
        if let Some(y) = self.next_row() {
            self.text(self.rect.min.x + MARGIN * self.unit, y, text, colour);
        }
    }

    fn slider(&mut self, id: u64, bar: WidgetRect, value: f32, scale: Scale, whole: bool) -> f32 {
        self.slider_typed(id, bar, value, scale, scale, whole)
    }

    /// As the `whole` row of `Visitor`, but a typed number may go past the bar's end, up to `typed_max`.
    #[cfg(feature = "aseprite")]
    pub(super) fn whole_typed(&mut self, key: &str, v: &mut u32, range: RangeInclusive<u32>, typed_max: u32) {
        if let Some(bar) = self.labelled(key) {
            let drag = Scale::Range(*range.start() as f32, *range.end() as f32);
            let typed = Scale::Range(*range.start() as f32, typed_max.max(*range.end()) as f32);
            let new = self.slider_typed(self.id(key), bar, *v as f32, drag, typed, true) as u32;
            if new != *v {
                *v = new;
                self.touch();
            }
        }
    }

    /// As `slider`, but a typed value is held to `typed` rather than to the drag's `scale`, so
    /// a number past the bar's end can be typed.
    fn slider_typed(&mut self, id: u64, bar: WidgetRect, value: f32, scale: Scale, typed: Scale, whole: bool) -> f32 {
        self.record(id, bar);
        let decimals = match scale {
            _ if whole => 0,
            Scale::Range(lo, hi) => decimals(hi - lo),
            Scale::Free(_) if value.fract() == 0.0 => 0,
            Scale::Free(step) => decimals(step * 100.0),
        };
        let round = |v: f32| if whole { v.round() } else { v };
        let mut value = value;
        if let Some((c, value_typed)) = self.p.pending_typed
            && c == id
        {
            value = round(typed.clamp(value_typed));
        }
        let hover = self.hovered(bar);
        if let Some(m) = self.clicked(bar) {
            let per_px = match scale {
                Scale::Range(lo, hi) => (hi - lo) / bar.size.x,
                Scale::Free(step) => step / self.unit,
            };
            self.p.active = Active::Drag { id, unrounded: value, per_px, from_x: m.x, last_x: m.x, moved: false };
        }
        let p = &mut *self.p;
        let mut ended = None;
        if let Active::Drag { id: a, unrounded, per_px, from_x, last_x, moved } = &mut p.active
            && *a == id
        {
            if let Some(m) = p.glance.mouse {
                let step = if p.glance.down(Key::Ctrl) { FINE } else { 1.0 };
                *unrounded = scale.clamp(*unrounded + (m.x - *last_x) * *per_px * step);
                *moved |= (m.x - *from_x).abs() >= CLICK_SLOP;
                *last_x = m.x;
                if *moved {
                    value = round(*unrounded);
                }
            }
            if !p.glance.down(MouseButton::Left) {
                ended = Some(!*moved);
            }
        }
        match ended {
            Some(true) => {
                let mut text = StackStr::new();
                let _ = write!(text, "{value:.decimals$}");
                p.active = Active::Typing { id, text, untouched: true };
            }
            Some(false) => p.active = Active::None,
            None => {}
        }
        let mut shown_typing = None;
        match &p.active {
            Active::Drag { id: a, .. } if *a == id => p.active_seen = true,
            Active::Typing { id: a, text, untouched } if *a == id => {
                p.active_seen = true;
                let mut shown = StackStr::<26>::new();
                let _ = write!(shown, "{}{}", text.as_str(), if *untouched { "" } else { "_" });
                shown_typing = Some((shown, *untouched));
            }
            _ => {}
        }
        let s = self.unit;
        if let Some((shown, untouched)) = shown_typing {
            self.rect(bar, TYPING);
            if untouched {
                let w = self.frame.debug_text_ink_width(self.font, shown.as_str());
                self.rect(WidgetRect { min: bar.min + Vec2::new(s, s), size: Vec2::new(w + 2.0 * s, bar.size.y - 2.0 * s) }, SELECTED);
            }
            self.text(bar.min.x + 2.0 * s, bar.min.y - s, shown.as_str(), TYPED);
            return value;
        }
        let dragging = matches!(self.p.active, Active::Drag { id: a, .. } if a == id);
        self.rect(bar, if hover || dragging && matches!(scale, Scale::Free(_)) { BAR_HOVER } else { BAR });
        if let Scale::Range(lo, hi) = scale {
            let share = if hi > lo { ((value - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
            self.rect(WidgetRect { min: bar.min, size: Vec2::new((bar.size.x * share).round(), bar.size.y) }, if dragging { FILL_ACTIVE } else { FILL });
        }
        let mut shown = StackStr::<24>::new();
        let _ = write!(shown, "{value:.decimals$}");
        let w = self.frame.debug_text_ink_width(self.font, shown.as_str());
        self.text(bar.min.x + bar.size.x - 2.0 * s - w, bar.min.y - s, shown.as_str(), TEXT);
        value
    }

    /// The panel's own side: a choice that changes no value of the game.
    fn side_row(&mut self) {
        let mut at = self.p.side as usize;
        if self.choose("side", &mut at, &["right", "left"]) {
            self.p.side = if at == 0 { TuneSide::Right } else { TuneSide::Left };
        }
    }

    /// True when no widget is held or typed into: a gesture on the panel is over.
    #[cfg_attr(not(any(feature = "tiled", feature = "aseprite")), allow(dead_code))]
    pub(super) fn idle(&self) -> bool {
        matches!(self.p.active, Active::None)
    }

    /// Draws a row a click acts on, `label` in it. True when it was clicked.
    #[cfg_attr(not(feature = "aseprite"), allow(dead_code))]
    pub(super) fn button(&mut self, key: &str, label: &str) -> bool {
        let Some(area) = self.labelled(key) else { return false };
        self.record(self.id(key), area);
        let (hover, clicked) = (self.hovered(area), self.clicked(area).is_some());
        self.rect(area, if hover { BAR_HOVER } else { BAR });
        let w = self.frame.debug_text_ink_width(self.font, label);
        self.text(area.centre().x - w * 0.5, area.min.y - self.unit, label, TEXT);
        clicked
    }

    /// Draws a row of text a tab types into itself: `text`, with a cursor while `typing`.
    /// True when it was clicked.
    #[cfg_attr(not(feature = "aseprite"), allow(dead_code))]
    pub(super) fn text_field(&mut self, key: &str, text: &str, typing: bool) -> bool {
        let Some(area) = self.labelled(key) else { return false };
        self.record(self.id(key), area);
        let (hover, clicked) = (self.hovered(area), self.clicked(area).is_some());
        let s = self.unit;
        self.rect(area, if typing { TYPING } else if hover { BAR_HOVER } else { BAR });
        let x = area.min.x + 2.0 * s;
        let w = self.text(x, area.min.y - s, text, if typing { TYPED } else { TEXT });
        if typing {
            self.text(x + w + s, area.min.y - s, "_", TYPED);
        }
        clicked
    }

    /// Draws a choice and steps it on a click. True when it stepped.
    pub(super) fn choose(&mut self, key: &str, at: &mut usize, names: &[impl AsRef<str>]) -> bool {
        self.choose_by(key, at, names.len(), |i| names[i].as_ref())
    }

    /// `choose` among `n` names that `name` gives by their place.
    pub(super) fn choose_by<'n>(&mut self, key: &str, at: &mut usize, n: usize, name: impl Fn(usize) -> &'n str) -> bool {
        let Some(area) = self.labelled(key) else { return false };
        self.record(self.id(key), area);
        if n == 0 {
            return false;
        }
        let hover = self.hovered(area);
        let stepped = self.clicked(area);
        if let Some(m) = stepped {
            *at = if m.x < area.centre().x { (*at + n - 1) % n } else { (*at + 1) % n };
        }
        let s = self.unit;
        self.rect(area, if hover { BAR_HOVER } else { BAR });
        let name = name((*at).min(n - 1));
        let w = self.frame.debug_text_ink_width(self.font, name);
        self.text(area.min.x + 2.0 * s, area.min.y - s, "<", LABEL_TEXT);
        self.text(area.min.x + area.size.x - 6.0 * s, area.min.y - s, ">", LABEL_TEXT);
        self.text(area.centre().x - w * 0.5, area.min.y - s, name, TEXT);
        stepped.is_some()
    }
}

impl Visitor for Ui<'_, '_> {
    fn group(&mut self, label: &str, contents: &mut dyn FnMut(&mut dyn Visitor)) {
        let id = self.id(label);
        let mut open = self.p.unfolded(id);
        if let Some(y) = self.next_row() {
            let s = self.unit;
            let r = WidgetRect { min: Vec2::new(self.rect.min.x + (MARGIN + self.indent) * s, y), size: Vec2::new(self.rect.size.x - (2.0 * MARGIN + self.indent) * s, (ROW - 1.0) * s) };
            self.record(id, r);
            let hover = self.hovered(r);
            if self.clicked(r).is_some() {
                self.p.toggle(id);
                open = !open;
            }
            self.rect(r, if hover { HEADING_HOVER } else { HEADING });
            self.text(r.min.x + 2.0 * s, y, if open { "-" } else { "+" }, TEXT);
            self.text(r.min.x + 9.0 * s, y, label, TEXT);
        }
        if open {
            self.indent += INDENT;
            contents(self);
            self.indent -= INDENT;
            self.y += 2.0 * self.unit;
        }
    }

    fn state_group(&mut self, label: &str, contents: &mut dyn FnMut(&mut dyn Visitor)) {
        let domain = std::mem::replace(&mut self.domain, Domain::World);
        self.group(label, contents);
        self.domain = domain;
    }

    fn number(&mut self, key: &str, v: &mut f32, range: RangeInclusive<f32>) {
        if let Some(bar) = self.labelled(key) {
            let new = self.slider(self.id(key), bar, *v, Scale::Range(*range.start(), *range.end()), false);
            if new != *v {
                *v = new;
                self.touch();
            }
        }
    }

    fn whole(&mut self, key: &str, v: &mut u32, range: RangeInclusive<u32>) {
        if let Some(bar) = self.labelled(key) {
            let new = self.slider(self.id(key), bar, *v as f32, Scale::Range(*range.start() as f32, *range.end() as f32), true) as u32;
            if new != *v {
                *v = new;
                self.touch();
            }
        }
    }

    fn free(&mut self, key: &str, v: &mut f32, step: f32) {
        if let Some(bar) = self.labelled(key) {
            let new = self.slider(self.id(key), bar, *v, Scale::Free(step), false);
            if new != *v {
                *v = new;
                self.touch();
            }
        }
    }

    fn switch(&mut self, key: &str, v: &mut bool) {
        let Some(area) = self.labelled(key) else { return };
        self.record(self.id(key), area);
        let hover = self.hovered(area);
        if self.clicked(area).is_some() {
            *v = !*v;
            self.touch();
        }
        let s = self.unit;
        let tick = WidgetRect { min: area.min, size: Vec2::splat(area.size.y) };
        self.rect(tick, if *v { ON } else if hover { BAR_HOVER } else { BAR });
        self.text(tick.min.x + tick.size.x + 3.0 * s, area.min.y - s, if *v { "on" } else { "off" }, TEXT);
    }

    fn color(&mut self, key: &str, v: &mut Color) {
        let id = self.id(key);
        if let Some(area) = self.labelled(key) {
            self.record(id, area);
            let s = self.unit;
            let swatch = WidgetRect { min: area.min, size: Vec2::new(area.size.y * 2.0, area.size.y) };
            self.frame.debug_rect(swatch.min, swatch.size, *v);
            let [r, g, b] = v.to_rgb8();
            let mut hex = StackStr::<8>::new();
            let _ = write!(hex, "#{r:02x}{g:02x}{b:02x}");
            self.text(swatch.min.x + swatch.size.x + 3.0 * s, area.min.y - s, hex.as_str(), TEXT);
        }
        let mut bytes = v.to_rgb8();
        self.indent += INDENT;
        for (i, part) in [".r", ".g", ".b"].into_iter().enumerate() {
            let Some(bar) = self.labelled(&part[1..]) else { continue };
            let new = self.slider(widget_id_on(id, part), bar, bytes[i] as f32, Scale::Range(0.0, 255.0), true) as u8;
            if new != bytes[i] {
                bytes[i] = new;
                *v = Color::rgb8(bytes[0], bytes[1], bytes[2]);
                self.touch();
            }
        }
        self.indent -= INDENT;
    }

    fn choice(&mut self, key: &str, at: &mut usize, names: &[&str]) {
        if self.choose(key, at, names) {
            self.touch();
        }
    }

    fn show(&mut self, key: &str, value: fmt::Arguments) {
        let Some(area) = self.labelled(key) else { return };
        self.record(self.id(key), area);
        let mut shown = StackStr::<48>::new();
        let _ = shown.write_fmt(value);
        self.text(area.min.x + 2.0 * self.unit, area.min.y - self.unit, shown.as_str(), SHOWN);
    }
}

impl crate::engine::EngineHost<'_> {
    /// Takes the panel's input for this frame, before any tick: the time controls' pause
    /// decides whether a press on an actor starts a move. `dt` is the real time that passed,
    /// which plays the Sheet Editor tab's tag.
    pub(crate) fn capture_for_panel(&mut self, game: &dyn crate::engine::GameDyn, dt: f64) {
        #[cfg(feature = "aseprite")]
        if self.panel.open && self.panel.tab == TuneTab::Sheets {
            self.panel.sheets.wait_ms += (dt * 1000.0) as f32;
        }
        #[cfg(not(feature = "aseprite"))]
        let _ = dt;
        #[cfg(feature = "sim-actors")]
        {
            let (actors, gfx) = (&self.sim.actors, &*self.renderer);
            let paused = self.timeline_core.is_paused(self.timeline_controls_ref());
            self.panel.capture_before_tick(
                self.input,
                |mouse| {
                    let at = gfx.window_to_world(mouse);
                    Some((actors.pick(at)?, at))
                },
                paused,
            );
        }
        #[cfg(not(feature = "sim-actors"))]
        self.panel.capture_before_tick(self.input);
        self.commit_panel_edit(game);
        if self.error_panel.take_click(self.input) {
            self.clear_error_panel();
        }
    }

    /// What the panel shows this frame, before anything is drawn.
    pub(crate) fn panel_values(&mut self) -> Values {
        #[cfg(feature = "sim-actors")]
        let inspected = {
            if self.panel.selected.is_some_and(|id| !self.sim.actors.alive(id)) {
                self.panel.select(None);
            }
            let mouse_world = self.panel.glance.mouse.map(|m| self.renderer.window_to_world(m));
            let step = self.panel.move_selected(self.panel.selected.is_some(), mouse_world);
            if let Some(a) = self.panel.selected.and_then(|id| self.sim.actors.get_mut(id))
                && step != Vec2::ZERO
            {
                (a.pos, a.prev) = (a.pos + step, a.prev + step);
                self.panel.state_pending = true;
            }
            self.panel.selected.and_then(|id| {
                if self.panel.vars_at != Some((id, self.sim.time.tick)) {
                    self.panel.vars_at = Some((id, self.sim.time.tick));
                    #[cfg(feature = "sim-actors")]
                    self.scripts.inspect(id, &mut self.panel.vars);
                }
                Some(Inspected { id, actor: *self.sim.actors.get(id)?, vars: self.panel.vars })
            })
        };
        #[cfg(feature = "sim-weather")]
        let world = {
            let w = &self.sim.weather;
            World {
                weather_on: w.is_on(),
                weather: w.state() as usize,
                wind: self.renderer.settings.wind.x,
                day: w.time_of_day().map(|t| (t, w.day_length())),
            }
        };
        #[cfg(not(feature = "sim-weather"))]
        let world = World {
            weather_on: false,
            weather: 0,
            wind: self.renderer.settings.wind.x,
            day: None,
        };
        #[cfg(feature = "tiled")]
        let pointer = {
            let to_world = |m| self.renderer.window_to_world(m);
            Pointer { mouse: self.panel.glance.mouse.map(to_world), press: self.panel.objects.press.take().map(|p| (p, to_world(p))) }
        };
        Values {
            settings: self.renderer.settings.clone(),
            world,
            debug_speed: self.timeline_core.debug_speed(self.timeline_controls_ref()),
            tick: self.sim.time.tick,
            #[cfg(feature = "sim-actors")]
            inspected,
            #[cfg(feature = "tiled")]
            pointer,
            #[cfg(all(feature = "foresight", feature = "rewind"))]
            pin: self.foresight.in_use().then(|| (self.foresight_pin(), self.panel.pin_key)),
        }
    }

    /// Puts what the panel changed in the frame into the engine.
    pub(crate) fn apply_panel(&mut self, game: &dyn crate::engine::GameDyn, values: Values, outcome: Outcome) {
        if outcome.settings {
            self.renderer.settings = values.settings;
            self.sync_wind();
            #[cfg(feature = "rewind")]
            crate::timeline::TimelineCore::set_debug_speed(self.timeline_controls, values.debug_speed);
        }
        #[cfg(feature = "sim-actors")]
        {
            if let Some(sel) = values.inspected.filter(|_| outcome.actor)
                && let Some(a) = self.sim.actors.get_mut(sel.id)
            {
                *a = Actor { prev: a.prev + (sel.actor.pos - a.pos), ..sel.actor };
            }
            if let Some(sel) = values.inspected.filter(|_| outcome.var) {
                #[cfg(feature = "sim-actors")]
                for (name, value) in sel.vars.changed_from(&self.panel.vars) {
                    self.scripts.set_var(sel.id, name, value);
                }
                self.panel.vars = sel.vars;
            }
        }
        if outcome.world {
            let world = values.world;
            #[cfg(feature = "sim-weather")]
            if self.sim.weather.is_on() {
                if self.sim.weather.state() != world.state() {
                    self.sim.weather.force(world.state(), 60);
                }
            } else {
                self.renderer.settings.wind.x = world.wind;
                self.sim.wind.x = world.wind;
                *self.synced_wind = self.sim.wind;
            }
            #[cfg(not(feature = "sim-weather"))]
            {
                self.renderer.settings.wind.x = world.wind;
                self.sim.wind.x = world.wind;
                *self.synced_wind = self.sim.wind;
            }
            #[cfg(feature = "sim-weather")]
            if let (Some((time, ticks)), Some(_)) = (world.day, self.sim.weather.time_of_day()) {
                self.sim.weather.set_day(time, ticks);
            }
        }
        if outcome.save {
            self.save_tuning();
        }
        #[cfg(all(feature = "foresight", feature = "rewind"))]
        if outcome.pin {
            self.toggle_pin();
        }
        #[cfg(feature = "tiled")]
        self.apply_objects();
        #[cfg(feature = "aseprite")]
        self.apply_sheets();
        self.commit_panel_edit(game);
        if self.error_panel.take_click(self.input) {
            self.clear_error_panel();
        }
    }

    fn save_tuning(&mut self) {
        let weather_on = self.sim.weather.is_on();
        match self.tuning.save(&self.renderer.settings, weather_on) {
            Ok(_) => self.panel.saved_for = SAVED_FRAMES,
            Err(e) => self.tuning.file_message(format!("could not save: {e}")),
        }
    }

    pub(crate) fn commit_panel_edit(&mut self, game: &dyn crate::engine::GameDyn) {
        if self.panel.take_commit() {
            #[cfg(feature = "rewind")]
            self.commit_edit(game);
            #[cfg(not(feature = "rewind"))]
            let _ = game;
        }
    }
}

impl<G: Game> Engine<G> {
    /// Opens or closes the tuning panel, as its hotkey does (SPEC 18.4).
    pub fn set_tune_panel(&mut self, open: bool) {
        if self.panel.open != open {
            self.panel.set_open(open);
            let (game, mut host) = self.split_host();
            host.commit_panel_edit(game);
        }
    }

    pub fn tune_panel_open(&self) -> bool {
        self.panel.open
    }

    /// Which side of the window the panel stands on. The panel's `side` row changes it, and it
    /// is kept while the game runs, not saved.
    pub fn set_tune_side(&mut self, side: TuneSide) {
        self.panel.side = side;
    }

    pub fn tune_side(&self) -> TuneSide {
        self.panel.side
    }

    /// Which tab the panel shows. A click on the panel's tab row changes it, and it is kept
    /// while the panel is closed and opened again, not saved.
    pub fn set_tune_tab(&mut self, tab: TuneTab) {
        self.panel.tab = tab;
    }

    pub fn tune_tab(&self) -> TuneTab {
        self.panel.tab
    }

    /// The keys that open and close the tuning panel: F3, or Select with Start on a pad, by
    /// default. `None` leaves only `set_tune_panel`.
    pub fn set_tune_keys(&mut self, keys: Option<TuneKeys>) {
        self.panel.keys = keys;
    }

    /// The actor the inspector shows: the last one clicked in the world while the panel was
    /// open, until a click in the world misses every actor or the actor is gone.
    #[cfg(feature = "sim-actors")]
    pub fn tune_selection(&self) -> Option<ActorId> {
        self.panel.selected
    }

    /// Where the panel drew the widget or heading `key` in the last frame, in window pixels:
    /// the bar of a number, the box of a switch, the whole row of a heading. `None` when it was
    /// not drawn: the panel closed, its group folded, or its row scrolled away. For tests and
    /// tools that drive the panel with the mouse.
    pub fn tune_widget_rect(&self, key: &str) -> Option<WidgetRect> {
        self.panel.rect_of(widget_id(key))
    }
}

/// While the panel is closed, the tuned values' messages (rule R10) are one short line at the
/// top left: how many there are and which key shows them. The panel's footer has them whole.
pub(crate) fn draw_messages(frame: &mut Frame, font: FontId, keys: Option<TuneKeys>) {
    let Some(tuning) = frame.take_tuning() else { return };
    let n = tuning.errors().len();
    let mut line = StackStr::<64>::new();
    let _ = write!(line, "{n} tuning message{}, ", if n == 1 { "" } else { "s" });
    let _ = match keys {
        Some(k) => write!(line, "{:?} shows them", k.open),
        None => write!(line, "the panel shows them"),
    };
    let s = frame.debug_scale() as f32;
    let w = frame.debug_text_ink_width(font, line.as_str());
    frame.debug_rect(Vec2::new(MARGIN * s, MARGIN * s), Vec2::new(w + 4.0 * s, ROW * s), rgb(PANEL));
    let at = Vec2::new((MARGIN + 2.0) * s, (MARGIN + (ROW - GLYPH) * 0.5) * s).round();
    frame.debug_text(font, at, line.as_str(), rgb(MESSAGE));
    frame.put_tuning(tuning);
}

/// Shader refusals (rule R10), one line each, under the tuning line when it is shown.
pub(crate) fn draw_shader_errors(frame: &mut Frame, font: FontId, lines: &[StackStr<120>], below_tuning: bool) {
    let s = frame.debug_scale() as f32;
    let mut y = MARGIN + if below_tuning { ROW } else { 0.0 };
    for line in lines {
        let w = frame.debug_text_ink_width(font, line.as_str());
        frame.debug_rect(Vec2::new(MARGIN * s, y * s), Vec2::new(w + 4.0 * s, ROW * s), rgb(PANEL));
        let at = Vec2::new((MARGIN + 2.0) * s, (y + (ROW - GLYPH) * 0.5) * s).round();
        frame.debug_text(font, at, line.as_str(), rgb(MESSAGE));
        y += ROW;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::GfxConfig;
    use crate::headless::Headless;

    struct Bench {
        h: Headless,
        panel: Panel,
        input: Input,
    }

    impl Bench {
        fn new() -> Bench {
            let h = Headless::new(GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() }, 2).unwrap();
            let mut panel = Panel::new();
            panel.set_open(true);
            Bench { h, panel, input: Input::default() }
        }

        fn frame(&mut self, visit: impl FnOnce(&mut dyn Visitor)) {
            self.panel.capture_before_tick(&mut self.input, |_| None, false);
            let font = self.h.renderer.small_font();
            self.h.renderer.set_window_size((640, 360));
            let mut frame = self.h.renderer.begin_frame();
            self.panel.run(&mut frame, font, |ui| visit(ui));
        }

        fn rect(&self, key: &str) -> WidgetRect {
            self.panel.rect_of(widget_id(key)).unwrap_or_else(|| panic!("no {key}"))
        }

        fn mouse(&mut self, at: Vec2, down: bool, visit: impl FnOnce(&mut dyn Visitor)) {
            self.input.mouse_window = at;
            self.input.set_mouse_button(MouseButton::Left, down);
            self.frame(visit);
        }
    }

    fn visit<'a>(n: &'a mut u32, c: &'a mut Color) -> impl FnOnce(&mut dyn Visitor) + 'a {
        move |v| {
            v.whole("n", n, 0..=10);
            v.color("c", c);
        }
    }

    fn rows<'a>(keys: &'a [String], values: &'a mut [f32]) -> impl FnOnce(&mut dyn Visitor) + 'a {
        move |v| {
            for (k, x) in keys.iter().zip(values.iter_mut()) {
                v.number(k, x, 0.0..=1.0);
            }
        }
    }

    #[test]
    fn whole_numbers_and_colours_drag_in_whole_steps() {
        let mut b = Bench::new();
        let (mut n, mut c) = (5u32, Color::rgb8(10, 20, 30));
        b.frame(visit(&mut n, &mut c));
        let bar = b.rect("n");
        assert_eq!(bar.size.x, 96.0, "the bar is 96 units wide");
        b.mouse(bar.centre(), true, visit(&mut n, &mut c));
        b.mouse(bar.centre() + Vec2::new(26.0, 0.0), true, visit(&mut n, &mut c));
        b.mouse(bar.centre() + Vec2::new(26.0, 0.0), false, visit(&mut n, &mut c));
        assert_eq!(n, 8, "26 pixels of 96 for 0 to 10 is 2.7, rounded to 3");
        let green = b.rect("c.g");
        b.mouse(green.centre(), true, visit(&mut n, &mut c));
        b.mouse(green.centre() + Vec2::new(48.0, 0.0), true, visit(&mut n, &mut c));
        b.mouse(green.centre() + Vec2::new(48.0, 0.0), false, visit(&mut n, &mut c));
        assert_eq!(c.to_rgb8(), [10, 148, 30], "half the bar is 127.5 more, rounded; the other bytes stay exact");
    }

    #[test]
    fn the_wheel_scrolls_rows_taller_than_the_window() {
        let mut b = Bench::new();
        let keys: Vec<String> = (0..60).map(|i| format!("row {i}")).collect();
        let mut values = [0.5f32; 60];
        b.frame(rows(&keys, &mut values));
        let before = b.rect("row 10");
        assert!(b.panel.rect_of(widget_id("row 59")).is_none(), "the last rows are below the window");
        b.input.mouse_window = Vec2::new(600.0, 100.0);
        b.input.scroll(-1.0);
        b.frame(rows(&keys, &mut values));
        b.frame(rows(&keys, &mut values));
        assert_eq!(b.rect("row 10").min.y, before.min.y - 30.0, "one line of the wheel is three rows");
        b.input.scroll(-100.0);
        b.frame(rows(&keys, &mut values));
        b.frame(rows(&keys, &mut values));
        assert!(b.panel.rect_of(widget_id("row 59")).is_some_and(|r| r.min.y + r.size.y <= 360.0), "scrolled to the end and no further");
        b.input.mouse_window = Vec2::new(100.0, 100.0);
        b.input.scroll(100.0);
        b.frame(rows(&keys, &mut values));
        assert!(b.panel.rect_of(widget_id("row 0")).is_none(), "the wheel beside the panel does not scroll it");
    }
}
