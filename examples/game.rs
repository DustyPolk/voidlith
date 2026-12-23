//! The reference game: a small action platformer in a cave you can dig through. It grows with
//! the engine; for now it is four rooms. Get from the left end of each to the glowing door on
//! its right. The third is a hillside under the open sky, the biggest room; the last room is
//! the warden's: its door is shut until the warden is broken, and is the way out. The game
//! begins at a title and ends at an end screen, from which it can be played again.
//!
//!   A / D or arrows  walk     Space or Up  jump     J or X  swing the pick: digs rubble, hurts enemies
//!   K or C  swing the sword: hurts enemies twice as much as the pick, digs nothing
//!   R  hold to turn time back, up to ten seconds: let go and play on from there
//!   F1  stats       F2  buffer inspector       Esc  quit
//!   Gamepad: left stick or d-pad to walk, the lower face button to jump, the left one for the
//!   pick, the right one for the sword, the left shoulder button to turn time back
//!   The prompts on screen name the keys or the pad's buttons, whichever was used last.
//!   Time controls: F5 pause, F6 step a tick, F7 slower, F8 faster, F9 and F10 scrub back and
//!   forward through the last ten seconds (with Shift: faster), F11 play again from there what
//!   was pressed. Scrub back, change a script, save it, press F11: the same input, the new code.
//!
//! The rooms are assets/room1.tmj, room2.tmj, hillside.tmj and room3.tmj, made in Tiled.
//! Some of their tile layers are not drawn: whatever is painted on "rubble" becomes rock that
//! can be dug away, "water" becomes water, "wood" wood, "crystal" rock that glows, "brambles" dry brambles too tough for
//! the pick (it strikes sparks from them, and they burn), "fire" is where wood catches fire
//! when the hero has gone by, "boss" is where the warden stands, and "exit" marks the way out.
//! An object of class "zapper" is a crystal that discharges into the water under it every
//! two seconds: the second room's puzzle is to burn through the brambles and wade across
//! the live water between the zaps.
//! The hero, its sword, the two kinds of enemy and the warden are Lua scripts in assets/scripts.
//! The first room is open to the sky over its left part, and the hillside is open all over.
//! The weather runs over them in a cycle that starts with play: rain, a thunderstorm, rain
//! again, cloud, a clear sky, cloud, and round again. Rain falls only where the sky is open,
//! wets the ground and fills the pits. The deep rooms are under the hill, and the weather is
//! off in them; it is where the cycle has got to when the hero comes out on the hillside.
//!
//! Run:                 cargo run --release --example game
//!                      (F4 saves a one-file .vlbug bug report under bugs/;
//!                       F12 saves the last ten seconds as a looping GIF under clips/;
//!                       --save <path> overrides the default save.vlsave path;
//!                       --bug <file> loads and replays a .vlbug bug report)
//! Scripted, no window: cargo run --release --example game -- --headless <output directory>
//! The cost of an idle tick in the second room: cargo run --release --example game -- --idle
//! That run saves the input of every tick as <output directory>/game_input.rein. To play
//! such a file back, with nobody at the keys:
//!                      cargo run --release --example game -- --replay <file>

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::actors::{Actors, Sensed};
use voidlith::world::materials::MaterialDef;
use voidlith::assets::{Rect, SpriteSheet};
use voidlith::audio::{Audio, Bus, MaterialSounds};
use voidlith::engine::WindowMode;
use voidlith::engine::bugs::BugReport;
use voidlith::gfx::Gi;
use voidlith::gfx::font::{Align, FontId};
use voidlith::gfx::menu::{Menu, MenuState, UiStyle};
use voidlith::gfx::particles::{ParticleKind, Spawn};
use voidlith::input::{InputDevice, InputLog, PadAxis, PadButton};
use voidlith::save::SaveKind;
use voidlith::sim::StateHash;
use voidlith::sim::locale::DEFAULT_LANG_DIR;
use voidlith::sim::transition::{Transition, TransitionLook};
use voidlith::sim::weather::{Climate, WeatherState};
use voidlith::tiled::load_tiled;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const PALETTE: &[u32] = &[
    0x0b0d1a, 0x1b1f33, 0x2d3350, 0x495273, 0x6d7a99, 0x9aa7bf, 0xcdd6e3, 0xffffff, 0x1f1410, 0x3b2418, 0x5c3a22, 0x855a32,
    0xb0834a, 0xd9b877, 0x10291c, 0x1e4a2a, 0x2f7336, 0x58a23f, 0x9bd14f, 0x4a0f16, 0x8f1d1d, 0xd1401f, 0xf07b23, 0xf9b83a,
    0xfdf07a, 0x152a54, 0x24509a, 0x3a86d6, 0x6fc3f0, 0xb5ecf7, 0x2a1640, 0x5a2a73, 0x9b4bb0, 0xe08ad8,
];

/// Layers: the room's background is at 10, the terrain (rubble and water) is in front of it at
/// 20, and the ground and the decor are in front of that, at 30 and 31: the map says so with
/// each layer's `layer` property. Actors are at 100.
const L_MAP: u8 = 10;
const L_RUBBLE: u8 = 20;
const L_DOOR: u8 = 40;

/// How far back the time controls can go.
pub const HISTORY_TICKS: usize = 600;

/// How long a clip of the last seconds is: F12 saves one under `clips/`, a looping GIF.
pub const CLIP_SECONDS: u32 = 10;

/// How many seconds of rolling history are kept for F4 `.vlbug` bug reports.
pub const BUG_SECONDS: u32 = 10;

/// Game-defined save format version stamped into `Config::save_version`.
pub const SAVE_VERSION: &str = "1";

/// How far back the player can turn time, and how many ticks each frame of it
/// goes back.
pub const REWIND_TICKS: usize = 600;
pub const REWIND_SPEED: u32 = 2;

/// Particle kinds, also used by the scripts: 0 is debris and pieces, 1 is sparks, 2 is drops of water.
const K_DEBRIS: u8 = 0;
const K_SPARK: u8 = 1;
const K_DROP: u8 = 2;

/// The first room's sky, open over its left part: dusk, darkened by the clouds the weather
/// brings.
const SKY_TOP: u32 = 0x1b2440;
const SKY_BOTTOM: u32 = 0x4a5878;
/// The most water the rain may add to the first room: enough to fill the pit's pool over,
/// not to flood the floor.
pub const RAIN_CELLS: u32 = 1500;

/// The colour of water, and of the rock put under the room's solid tiles.
const WATER: [u8; 4] = [0x3a, 0x86, 0xd6, 255];
const BEDROCK: [u8; 4] = [0x1f, 0x14, 0x10, 255];

/// The rooms in the order they are played, and whether each is deep: dark, and lit by
/// what glows in it (global illumination) more than by lamps.
const ROOMS: [(&str, bool); 4] = [("assets/room1.tmj", false), ("assets/room2.tmj", true), ("assets/hillside.tmj", false), ("assets/room3.tmj", true)];
/// The rooms lie side by side in one world, this far apart, so that going through a door
/// is moving the hero and nothing has to be loaded or thrown away.
const ROOM_GAP: f32 = 64.0;
/// The camera looks at a point this far above the hero's feet, and lets the hero move this
/// far from it each way before following: a jump does not drag the view up and down.
const CAM_ABOVE: Vec2 = Vec2::new(0.0, -20.0);
const CAM_DEAD_ZONE: Vec2 = Vec2::new(8.0, 16.0);
/// The rooms are made of tiles of this many pixels.
const TILE: u32 = 8;
/// The end screen takes a press this many ticks after the door was reached, not before:
/// a press meant for a jump does not start the game again.
pub const AGAIN_AFTER: u64 = 60;
/// The longest the scripted run may take from the title to the way out.
pub const PLAY_TICKS: u64 = 6000;

/// What the game is showing.
/// What waits for a fade to cover the picture (SPEC 9.10): the change happens out of sight.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Pending {
    /// Play begins, from the title or, `again`, from the end.
    Begin { again: bool },
    /// The hero goes through the door into the next room.
    Door,
    /// The pause screen's "back to the title": the world is made again and the title shows.
    Title,
}

#[derive(Default)]
struct LitFor(Option<usize>);

impl Clone for LitFor {
    fn clone(&self) -> Self {
        LitFor(None)
    }
}

/// The file the panel's Save writes and the game loads, in a shipped build too.
const TUNING: &str = "assets/tuning/game.json";

/// The pause screen (Escape or the pad's Start): the world is held and its sound paused.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct PauseMenu {
    /// The tick it opened, for the picture to dim in.
    pub opened: u64,
    /// The tick it began to close, for the picture to brighten again; the world goes on
    /// when it has.
    pub closing: Option<u64>,
}

/// Locale codes selectable from the Options screen (`assets/lang/<code>.json`).
pub const LANGUAGES: [&str; 2] = ["en", "de"];
const PAUSE_MENU_COUNT: usize = 5;
const VOLUME_STEP: f32 = 0.1;
const SHAKE_STEP: f32 = 0.1;

/// Menu Kit container rectangles on the 320x180 pixel grid.
const TITLE_MENU_RECT: Rect = Rect { x: 100, y: 78, w: 120, h: 52 };
const PAUSE_MENU_RECT: Rect = Rect { x: 96, y: 52, w: 128, h: 72 };
const OPTIONS_MENU_RECT: Rect = Rect { x: 24, y: 10, w: 272, h: 156 };

/// Presentation-only mirror of live **Player Prefs** for drawing the Options screen without
/// allocations (never stored in `CaveSave` or hashed in `state_hash`, ADR-0015).
#[derive(Copy, Clone, Debug)]
struct OptionsView {
    master: f32,
    music: f32,
    sfx: f32,
    window_mode: usize,
    vsync: bool,
    language: usize,
    reduce_flashes: bool,
    shake_scale: f32,
}

impl OptionsView {
    fn from_ctx(ctx: &Ctx) -> Self {
        let a = ctx.prefs().audio();
        let c = ctx.prefs().comfort();
        OptionsView {
            master: a.master,
            music: a.music,
            sfx: a.effects,
            window_mode: usize::from(ctx.prefs().window_mode() == WindowMode::Fullscreen),
            vsync: ctx.prefs().vsync(),
            language: language_index(ctx.locale().active_locale()),
            reduce_flashes: c.reduce_flashes,
            shake_scale: c.shake_scale,
        }
    }
}

fn language_index(code: &str) -> usize {
    LANGUAGES.iter().position(|&c| c == code).unwrap_or(0)
}

/// Primary binding slot edited by Options `key_capture` rows for the active device:
/// slot 0 is the primary keyboard binding; gamepad bindings sit at slot 2 (slot 1 for `rewind`).
fn rebind_slot(action: &str, device: InputDevice) -> usize {
    match device {
        InputDevice::Keyboard => 0,
        InputDevice::Gamepad => match action {
            "rewind" => 1,
            _ => 2,
        },
    }
}

/// Cohesive **Menu Kit** style using Lantern Deep's quantized palette and `small` pixel font.
fn cave_menu_style(small: FontId) -> UiStyle {
    UiStyle::default()
        .font(small)
        .padding(4)
        .spacing(1)
        .row_height(9)
        .slider_size(48, 5)
        .bg(Color::hex(0x0b0d1a))
        .border_color(Color::hex(0x495273))
        .item_bg(Color::hex(0x1b1f33))
        .item_focus_bg(Color::hex(0x2d3350))
        .item_active_bg(Color::hex(0x24509a))
        .text(Color::hex(0xcdd6e3))
        .text_focus(Color::hex(0xfdf07a))
        .text_muted(Color::hex(0x6d7a99))
        .accent(Color::hex(0xf9b83a))
        .danger(Color::hex(0xd1401f))
}

/// Ticks the picture takes to dim when the pause screen opens, and to brighten when it closes.
pub const PAUSE_TICKS: u64 = 8;
/// The hero's health when full: the pips the HUD shows.
pub const HERO_HEALTH: f32 = 5.0;

/// Each half of the fade between rooms and from the title: to black, then back.
pub const FADE_TICKS: u32 = 18;

#[derive(Copy, Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Phase {
    /// The title: the first room with nobody in it, until the jump key is pressed.
    Title,
    Play,
    /// The hero has gone through the last door. The jump key starts the game again.
    End,
}

/// What a cell of the world is to become in the terrain. The rooms say so with their
/// instruction layers and their solid tiles.
#[derive(Copy, Clone, PartialEq)]
enum Cell {
    Open,
    Rubble,
    Water,
    Wood,
    Crystal,
    Brambles,
    Solid,
}

#[derive(Clone)]
struct Torch {
    pos: Vec2,
    radius: f32,
    color: Color,
    room: usize,
}

/// One room of the game, as a part of the world.
#[derive(Clone)]
pub struct Room {
    /// The room's box in world pixels.
    pub min: Vec2,
    pub max: Vec2,
    /// The way out, as a box in world pixels.
    pub exit: (Vec2, Vec2),
    /// Where the hero's feet are when it comes in.
    pub start: Vec2,
    /// Dark, and lit by what glows in it.
    pub deep: bool,
}

/// A crystal that discharges into the water under it every `ZAP_EVERY` ticks while the hero
/// is in its room.
#[derive(Clone)]
pub struct Zapper {
    pub at: Vec2,
    pub room: usize,
}

/// How often a zapper discharges, in ticks, and how strongly.
pub const ZAP_EVERY: u64 = 120;
const ZAP_STRENGTH: u8 = 220;

/// A place where wood catches fire once the hero has gone by.
#[derive(Clone)]
struct Fuse {
    at: Vec2,
    room: usize,
    lit: bool,
}

/// The game's own state. It is `Clone` so that the engine can save it in a snapshot and
/// turn the game back (SPEC.md section 15.2); see its `clone_from`.
pub struct Cave {
    /// The room whose light was last set. Settings are not in snapshots, so a snapshot's copy
    /// is empty and the light is set again after going back in time.
    lit_for: LitFor,
    pub phase: Phase,
    /// The tick play began at: the time shown counts from it.
    pub started_at: u64,
    /// Ticks spent on the pause screen since play began: they are not play. The time shown
    /// and the weather's cycle leave them out.
    pub paused_for: u64,
    /// The hero, while there is one: there is none at the title and none at the end.
    pub player: Option<ActorId>,
    /// What the terrain is made from, a cell for each tile of the world, and how many cells
    /// are in a row. Kept so that the terrain can be made again when the game is played again.
    cells: std::sync::Arc<[Cell]>,
    world_cols: u32,
    /// Who lives in the rooms: the name of a sprite sheet, and where the feet are.
    spawns: std::sync::Arc<[(String, Vec2)]>,
    torches: Vec<Torch>,
    pub rooms: Vec<Room>,
    /// The room the hero is in.
    pub room: usize,
    /// What happens when the fade running now has covered the picture.
    pub pending: Option<Pending>,
    /// The pause screen, while it is open.
    pub pause: Option<PauseMenu>,
    /// The hero's health as its script last left it, for the HUD.
    pub health: f32,
    /// The built-in font with lower case, for the HUD and the pause screen.
    small: FontId,
    /// How wide the word "Health" is in it, for the pips after it.
    health_width: f32,
    /// A pip of health, full and empty.
    s_pip: [Sprite; 2],
    fuses: Vec<Fuse>,
    /// The way out of the room the hero is in, as a box in world pixels.
    pub exit: (Vec2, Vec2),
    /// The door of the room the hero is in is shut: a boss is alive in the room.
    pub shut: bool,
    /// The tick the player reached the last room's exit.
    pub won_at: Option<u64>,
    /// Follows the hero inside the room it is in.
    cam: Camera,
    /// The door's hum, which is at the door of the room the hero is in.
    hum: voidlith::audio::VoiceId,
    pub enemies: usize,
    pub last_error: String,
    tick: u64,
    s_door: Sprite,
    s_title: Sprite,
    /// Is the hero in water?
    pub wet: bool,
    /// How many times the hero has gone into water.
    pub splashes: u32,
    pub zappers: Vec<Zapper>,
    /// The tick a zapper last discharged.
    pub last_zap: u64,
    /// Where pause-menu "Save" writes and title-screen "Continue" reads (`None` disables auto-detection).
    save_path: std::sync::Arc<Option<PathBuf>>,
    /// Whether `voidlith::save::peek_header` found a valid `.vlsave` at `save_path`.
    pub has_save: bool,
    /// **Menu Kit** style shared across Title, Pause, and Options screens.
    menu_style: UiStyle,
    /// **Menu Kit** state for the title menu.
    pub title_menu: MenuState,
    /// **Menu Kit** state for the pause menu.
    pub pause_menu: MenuState,
    /// **Menu Kit** state for the Options screen.
    pub options_menu: MenuState,
    /// Whether the Options screen is open (from either Title or Pause).
    pub options_open: bool,
    /// Presentation-only mirror of **Player Prefs** for drawing Options without allocating.
    options: OptionsView,
    /// Brief feedback shown on the title/pause screen after choosing "Save" or "Continue".
    pub save_notice: String,
    save_notice_ok: bool,
    save_notice_ticks: u32,
    awaiting_save_result: bool,
    awaiting_load_result: bool,
    hum_dirty: bool,
}

#[derive(Serialize, Deserialize)]
struct CaveSave {
    phase: Phase,
    started_at: u64,
    paused_for: u64,
    player: Option<f64>,
    room: usize,
    pending: Option<Pending>,
    pause: Option<PauseMenu>,
    #[serde(default)]
    pause_choice: usize,
    health: f32,
    fuses_lit: Vec<bool>,
    exit: ([f32; 2], [f32; 2]),
    shut: bool,
    won_at: Option<u64>,
    cam: Camera,
    enemies: usize,
    tick: u64,
    wet: bool,
    splashes: u32,
    last_zap: u64,
}

fn has_valid_save(path: Option<&Path>) -> bool {
    let Some(path) = path else { return false };
    matches!(
        voidlith::save::peek_header(path),
        Ok(h) if h.kind == SaveKind::WorldSave
            && voidlith::save::is_readable_version(h.format_version)
            && (h.game_version.is_empty() || h.game_version == SAVE_VERSION)
    )
}

/// Written out instead of derived for the sake of `clone_from`: a rewind saves the game
/// into an older snapshot every tick, and a derived `clone_from` makes every list again. This
/// one reuses their memory, so a save allocates nothing. `..*from` copies the plain fields, and
/// a new field that is not `Copy` is a compile error here until it is handled.
impl Clone for Cave {
    fn clone(&self) -> Self {
        let (torches, rooms, fuses, zappers, last_error, save_notice) = (self.torches.clone(), self.rooms.clone(), self.fuses.clone(), self.zappers.clone(), self.last_error.clone(), self.save_notice.clone());
        Cave {
            torches,
            rooms,
            fuses,
            zappers,
            last_error,
            save_notice,
            lit_for: self.lit_for.clone(),
            cells: self.cells.clone(),
            spawns: self.spawns.clone(),
            save_path: self.save_path.clone(),
            ..*self
        }
    }

    fn clone_from(&mut self, from: &Self) {
        use std::mem::take;
        let (mut torches, mut rooms, mut fuses, mut zappers, mut last_error, mut save_notice) = (take(&mut self.torches), take(&mut self.rooms), take(&mut self.fuses), take(&mut self.zappers), take(&mut self.last_error), take(&mut self.save_notice));
        torches.clone_from(&from.torches);
        rooms.clone_from(&from.rooms);
        fuses.clone_from(&from.fuses);
        zappers.clone_from(&from.zappers);
        last_error.clone_from(&from.last_error);
        save_notice.clone_from(&from.save_notice);
        *self = Cave {
            torches,
            rooms,
            fuses,
            zappers,
            last_error,
            save_notice,
            lit_for: from.lit_for.clone(),
            cells: from.cells.clone(),
            spawns: from.spawns.clone(),
            save_path: from.save_path.clone(),
            ..*from
        };
    }
}

/// A short sound made from numbers, since the game has no sound files yet: a tone that
/// slides from one pitch to another and dies away, square or round, with hiss mixed in.
fn blip(from_hz: f32, to_hz: f32, seconds: f32, hiss: f32, square: bool) -> Sound {
    const RATE: u32 = 22_050;
    let frames = (seconds * RATE as f32) as usize;
    let (mut phase, mut seed) = (0.0f32, 0x2545_f491u32);
    let samples = (0..frames)
        .map(|i| {
            let t = i as f32 / frames as f32;
            phase += (from_hz + (to_hz - from_hz) * t) / RATE as f32;
            let tone = if !square {
                (phase * std::f32::consts::TAU).sin()
            } else if phase.fract() < 0.5 {
                1.0
            } else {
                -1.0
            };
            // A small generator of its own: the sound must be the same on every run.
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = (seed >> 8) as f32 / 8_388_608.0 - 1.0;
            (tone * (1.0 - hiss) + noise * hiss) * (1.0 - t) * (1.0 - t) * 0.4
        })
        .collect();
    Sound::from_samples(RATE, 1, samples).expect("a mono sound")
}

/// The door's hum: a second of two low notes a fifth apart with a thin high ring on top,
/// which wavers, and which ends where it began so that it can go round. The ring is what
/// a wall takes away.
fn hum() -> Sound {
    let samples = (0..MUSIC_RATE)
        .map(|i| {
            let turn = i as f32 / MUSIC_RATE as f32 * std::f32::consts::TAU;
            ((turn * 110.0).sin() + 0.6 * (turn * 165.0).sin() + 0.25 * (turn * 1320.0).sin()) * (0.8 + 0.2 * (turn * 3.0).sin()) * 0.2
        })
        .collect();
    Sound::from_samples(MUSIC_RATE, 1, samples).expect("a mono sound")
}

/// Music made from numbers: one soft plucked note per step, at these pitches in hertz.
/// Each note starts and ends at silence, so the tune can be cut between any two notes.
fn tune(notes: &[f32], step_seconds: f32) -> Sound {
    let step = (step_seconds * MUSIC_RATE as f32) as usize;
    let samples = notes
        .iter()
        .flat_map(|&hz| {
            (0..step).map(move |i| {
                let (t, phase) = (i as f32 / step as f32, i as f32 * hz / MUSIC_RATE as f32 * std::f32::consts::TAU);
                // A quick rise and a long fall, with a little of the octave above for colour.
                (phase.sin() + 0.3 * (phase * 2.0).sin()) * (t * 40.0).min(1.0) * (1.0 - t) * (1.0 - t) * 0.3
            })
        })
        .collect();
    Sound::from_samples(MUSIC_RATE, 1, samples).expect("a mono sound")
}

/// The cave's tune from its first note, going back to the end of the first bar each time
/// it reaches its end.
fn cave_tune(ctx: &Ctx) -> Option<Play> {
    let first_bar = CAVE_INTRO.len() * (MUSIC_STEP * MUSIC_RATE as f32) as usize;
    Some(Play::new(ctx.audio.sound("cave")?).loop_from(first_bar).volume(0.5))
}

const MUSIC_RATE: u32 = 22_050;
/// Seconds per note of the music.
const MUSIC_STEP: f32 = 0.3;
/// The cave's tune: a bar that is played once, then four bars that repeat.
const CAVE_INTRO: [f32; 4] = [110.0, 164.81, 220.0, 164.81];
const CAVE_LOOP: [f32; 16] =
    [110.0, 164.81, 220.0, 261.63, 329.63, 261.63, 220.0, 164.81, 87.31, 130.81, 174.61, 220.0, 261.63, 220.0, 174.61, 130.81];
/// What plays once the door is reached.
const WON_TUNE: [f32; 8] = [130.81, 164.81, 196.0, 261.63, 329.63, 392.0, 329.63, 261.63];

/// The warden: a golem of crystal, 20 pixels by 17, standing on the bottom row.
const WARDEN: [&str; 17] = [
    "......w......w......",
    ".....wcw....wcw.....",
    ".....ccc....ccc.....",
    "...##cbc####cbc##...",
    "..#bbbbbbbbbbbbbb#..",
    ".#bbccccccccccccbb#.",
    ".#bcceeccccccceecb#.",
    ".#bcceeccccccceecb#.",
    ".#bccccccccccccccb#.",
    ".#bccmmmmmmmmmmccb#.",
    ".#bccmwmwmwmwmmccb#.",
    ".#bccccccccccccccb#.",
    ".#bbccccccccccccbb#.",
    "..#bbbbbbbbbbbbbb#..",
    "..#bb##bbbbbb##bb#..",
    "..#bb#.#bbbb#.#bb#..",
    "..###...####...###..",
];

/// The letters of the game's name, 5 pixels by 7. The title draws them three times as large.
const LETTERS: [(char, [&str; 7]); 8] = [
    ('L', ["#....", "#....", "#....", "#....", "#....", "#....", "#####"]),
    ('A', [".###.", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"]),
    ('N', ["#...#", "##..#", "#.#.#", "#.#.#", "#..##", "#...#", "#...#"]),
    ('T', ["#####", "..#..", "..#..", "..#..", "..#..", "..#..", "..#.."]),
    ('E', ["#####", "#....", "#....", "####.", "#....", "#....", "#####"]),
    ('R', ["####.", "#...#", "#...#", "####.", "#.#..", "#..#.", "#...#"]),
    ('D', ["####.", "#...#", "#...#", "#...#", "#...#", "#...#", "####."]),
    ('P', ["####.", "#...#", "#...#", "####.", "#....", "#....", "#...."]),
];

/// The game's name in large letters, as one sprite: lamplight above, embers below, and a
/// dark shadow down and to the right.
fn title_sprite(gfx: &mut Renderer, name: &str) -> Sprite {
    const SCALE: u32 = 3;
    let (w, h) = (name.len() as u32 * 6 * SCALE, 7 * SCALE + 2);
    let mut px = vec![0u8; (w * h * 4) as usize];
    // The shadow first, then the letters over it.
    for (shift, shadow) in [(2, true), (0, false)] {
        for (n, ch) in name.chars().enumerate() {
            let Some((_, rows)) = LETTERS.iter().find(|(c, _)| *c == ch) else { continue };
            for y in 0..7 * SCALE {
                for x in 0..5 * SCALE {
                    if rows[(y / SCALE) as usize].as_bytes()[(x / SCALE) as usize] != b'#' {
                        continue;
                    }
                    let hex: u32 = if shadow { 0x1f1410 } else if y < 3 * SCALE { 0xfdf07a } else if y < 5 * SCALE { 0xf9b83a } else { 0xf07b23 };
                    let i = (((y + shift) * w + n as u32 * 6 * SCALE + x + shift) * 4) as usize;
                    px[i..i + 4].copy_from_slice(&[(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255]);
                }
            }
        }
    }
    gfx.sprite_from_rgba(w, h, &px, (0, 0))
}

/// The weather over the open rooms goes round this cycle, which starts again with every game:
/// each stage is a state, the seconds it lasts, and the seconds the weather takes to blend
/// into it. A round is two minutes and a quarter.
const WEATHER_CYCLE: [(WeatherState, u64, u32); 6] = [
    (WeatherState::Rain, 30, 1),
    (WeatherState::Storm, 25, 6),
    (WeatherState::Rain, 15, 6),
    (WeatherState::Cloudy, 20, 10),
    (WeatherState::Clear, 30, 10),
    (WeatherState::Cloudy, 15, 8),
];
/// Coming out from under the hill, the weather blends in over this many ticks.
const WEATHER_RETURNS: u32 = 120;
/// The hillside, the room that runs a day, and how many ticks its day takes:
/// it starts a little before dawn when the hero comes out, and the sun crosses the sky in
/// ten seconds and the moon in ten more.
const HILLSIDE: usize = 2;
const HILLSIDE_DAY: u32 = 1200;

/// The state of the weather's cycle `ticks` after play began, and its blend in ticks.
pub fn weather_stage(ticks: u64) -> (WeatherState, u32) {
    let round: u64 = WEATHER_CYCLE.iter().map(|stage| stage.1 * 60).sum();
    let mut into = ticks % round;
    for (state, seconds, blend) in WEATHER_CYCLE {
        if into < seconds * 60 {
            return (state, blend * 60);
        }
        into -= seconds * 60;
    }
    unreachable!("the stages fill the round")
}

/// The sword the hero carries, in four frames of 16 by 16 held at the hand: at rest, then the
/// swing, raised, across with its trail, and down.
const SWORD: [[&str; 16]; 4] = [
    [
        "................", "................", "................", "................",
        "..........wl....", ".........wl.....", "........wl......", ".......wl.......",
        "....g.wl........", ".....g..........", "....h.g.........", "...h............",
        "..p.............", "................", "................", "................",
    ],
    [
        "................", "................", "....w...........", "....wl..........",
        "....wl..........", "....wl..........", "....wl..........", "....wl..........",
        "....wl..........", "...ggg..........", "....h...........", "....p...........",
        "................", "................", "................", "................",
    ],
    [
        "................", "......aa........", "........aa......", "..........a.....",
        "...........a....", "............a...", ".............a..", ".............a..",
        "..............a.", ".....g..........", "..phhgwwwwwwwww.", ".....gllllllll..",
        "................", "................", "................", "................",
    ],
    [
        "................", "................", "................", "................",
        "................", "................", "................", "................",
        "..p.............", "...h............", "....h.g.........", ".....g..........",
        "....g.wl........", ".......wl.......", "........wl......", ".........wl.....",
    ],
];

/// Makes the terrain from the cells of the world: the rubble becomes speckled rock, pixel
/// by pixel, and the water becomes water, which lies in the pit on the bedrock under the tiles.
fn lay_terrain(terrain: &mut Terrain, cells: &[Cell], world_cols: u32) {
    terrain.generate_materials(|x, y| match cells[((y / TILE) * world_cols + x / TILE) as usize] {
        Cell::Open => None,
        Cell::Water => Some((WATER, Material::Water)),
        Cell::Solid => Some((BEDROCK, Material::Bedrock)),
        Cell::Rubble => {
            let n = speckle(x / 2, y / 2) * 0.7 + speckle(x, y) * 0.3;
            let hex: u32 = if n < 0.3 { 0x3b2418 } else if n < 0.62 { 0x5c3a22 } else if n < 0.9 { 0x855a32 } else { 0xb0834a };
            Some(([(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255], Material::Rock))
        }
        // Dry brambles: tangled stems, too tough for the pick, that burn.
        Cell::Brambles => {
            let hex: u32 = if speckle(x, y) < 0.35 { 0x5c6a2a } else if speckle(x / 2, y / 3) < 0.5 { 0x8a8a3a } else { 0x6f7a30 };
            Some(([(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255], Material::Grass))
        }
        // Planks: the grain runs along them.
        Cell::Wood => {
            let hex: u32 = if y % 4 == 3 { 0x3b2418 } else if speckle(x / 3, y) < 0.3 { 0x5c3a22 } else { 0x855a32 };
            Some(([(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255], Material::Wood))
        }
        // Crystal: rock that glows. The fourth byte says how strongly.
        Cell::Crystal => {
            let hex: u32 = if speckle(x / 2, y / 2) < 0.25 { 0xb5ecf7 } else { 0x6fc3f0 };
            Some(([(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 110], Material::Rock))
        }
    });
}

/// A repeatable number from 0 to 1 for a pixel, for speckling the rubble.
fn speckle(x: u32, y: u32) -> f32 {
    let n = (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)).wrapping_mul(2_654_435_761);
    (n >> 8) as f32 / 16_777_216.0
}

impl Cave {
    pub fn new(ctx: &mut Ctx, save_path: Option<PathBuf>) -> Self {
        // Flat pixel-font localization tables (`assets/lang/en.json`, `assets/lang/de.json`).
        ctx.load_locales(DEFAULT_LANG_DIR).expect("locales");

        // What the player does, by name. The hero's script asks for these, not for keys.
        ctx.input.bind_axis("move", Key::A, Key::D);
        ctx.input.bind_axis("move", Key::Left, Key::Right);
        ctx.input.bind("jump", [Key::Space, Key::Up]);
        ctx.input.bind("dig", [Key::J, Key::X]);
        ctx.input.bind("attack", [Key::K, Key::C]);
        // The same on a gamepad: the left stick or the d-pad, and three face buttons.
        ctx.input.bind_pad_axis("move", PadAxis::LeftX);
        ctx.input.bind_axis("move", PadButton::DPadLeft, PadButton::DPadRight);
        ctx.input.bind("jump", [PadButton::South]);
        ctx.input.bind("dig", [PadButton::West]);
        ctx.input.bind("attack", [PadButton::East]);
        ctx.input.bind("rewind", [Key::R]);
        ctx.input.bind("rewind", [PadButton::L1]);
        // Pause toggle: Escape or the pad's Start. Title, pause, and Options navigation is
        // driven exclusively by **Menu Kit** (`voidlith::gfx::menu`).
        ctx.input.bind("pause", [Key::Escape]);
        ctx.input.bind("pause", [PadButton::Start]);
        let small = ctx.gfx.small_font();
        let health_width = ctx.gfx.font(small).width(ctx.tr_raw("hud.health"));
        let menu_style = cave_menu_style(small);
        let options = OptionsView::from_ctx(ctx);
        let s_pip = [
            ctx.gfx.sprite_from_rows(&["RR.RR", "RRRRR", ".RRR.", "..R.."], &[('R', 0xd1401f)], (0, 0)),
            ctx.gfx.sprite_from_rows(&["DD.DD", "D.D.D", ".D.D.", "..D.."], &[('D', 0x5a3a4a)], (0, 0)),
        ];

        // Sounds, by the names the hero's script and `update` play them under.
        ctx.audio.add("jump", blip(300.0, 720.0, 0.12, 0.0, true));
        ctx.audio.add("dig", blip(170.0, 60.0, 0.16, 0.75, false));
        ctx.audio.add("hit", blip(520.0, 110.0, 0.11, 0.35, true));
        ctx.audio.add("hurt", blip(240.0, 80.0, 0.28, 0.2, true));
        ctx.audio.add("pop", blip(760.0, 180.0, 0.2, 0.3, false));
        ctx.audio.add("door", blip(440.0, 1320.0, 0.7, 0.0, false));
        ctx.audio.add("splash", blip(900.0, 260.0, 0.22, 0.9, false));
        ctx.audio.add("slam", blip(130.0, 45.0, 0.32, 0.6, false));
        ctx.audio.add("zap", blip(1800.0, 900.0, 0.18, 0.85, true));
        ctx.audio.add("slash", blip(1400.0, 300.0, 0.12, 0.7, false));
        ctx.audio.add("roar", blip(90.0, 40.0, 0.6, 0.5, true));
        // The cave's materials are heard where they are: fuses and burning grass crackle,
        // water runs, rubble lands, made from noise by the engine (SPEC 16.5).
        ctx.audio.materials = MaterialSounds::made();
        ctx.audio.add("cave", tune(&[&CAVE_INTRO[..], &CAVE_LOOP[..]].concat(), MUSIC_STEP));
        ctx.audio.add("won", tune(&WON_TUNE, MUSIC_STEP));
        if let Some(cave) = cave_tune(ctx) {
            ctx.audio.play_music(cave, 0.0);
        }

        let gfx = &mut *ctx.gfx;
        gfx.set_palette(Some(Palette::from_hex(PALETTE)));
        gfx.settings.lighting = true;
        gfx.settings.ambient = Color::linear(0.2, 0.22, 0.38);
        (gfx.settings.sky_top, gfx.settings.sky_bottom) = (Color::hex(SKY_TOP), Color::hex(SKY_BOTTOM));
        ctx.sim.weather.rainfall.max_rain_cells = RAIN_CELLS;
        gfx.settings.light_bands = 5.0;
        gfx.settings.dither = 0.8;
        gfx.settings.bloom = 0.8;
        gfx.particles.set_kind(K_DEBRIS, ParticleKind { layer: 110, ..Default::default() });
        gfx.particles.set_kind(K_SPARK, ParticleKind { gravity: 0.04, bounce: 0.5, emissive: 1.0, fade_ticks: 20.0, layer: 111, ..Default::default() });
        gfx.particles.set_kind(K_DROP, ParticleKind { bounce: 0.0, fade_ticks: 6.0, layer: 112, ..Default::default() });

        // The rooms, side by side in one world. Some of their layers are instructions, not
        // pictures: they are taken out of the maps, and say what each cell of the world is
        // to become in the terrain, if anything.
        let mut placed = Vec::new();
        let mut across = 0.0f32;
        for (path, deep) in ROOMS {
            let origin = Vec2::new(across, 0.0);
            let index = load_tiled(gfx, &mut ctx.sim.world, path, origin, L_MAP).expect("room");
            let map = &ctx.sim.world.tilemaps[index];
            assert_eq!(map.tile, (TILE, TILE), "{path}: the rooms are made of 8 pixel tiles");
            let size = Vec2::new((map.size.0 * TILE) as f32, (map.size.1 * TILE) as f32);
            placed.push((index, origin, size, deep));
            across += size.x + ROOM_GAP;
        }
        let world = Vec2::new(across - ROOM_GAP, placed.iter().map(|room| room.2.y).fold(0.0, f32::max));
        let world_cols = world.x as u32 / TILE;
        let mut cells = vec![Cell::Open; (world_cols * (world.y as u32 / TILE)) as usize];
        let (mut rooms, mut fuses, mut objects, mut bosses) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (number, &(index, origin, size, deep)) in placed.iter().enumerate() {
            let map = &mut ctx.sim.world.tilemaps[index];
            let (cols, rows) = map.size;
            // Where a cell of this room is in the world's grid, and in the world.
            let at = |tx: u32, ty: u32| (ty * world_cols + origin.x as u32 / TILE + tx) as usize;
            let corner = |tx: u32, ty: u32| origin + Vec2::new((tx * TILE) as f32, (ty * TILE) as f32);
            let (mut exit_min, mut exit_max) = (origin + size, origin);
            for layer in 0..map.layers.len() {
                let kind = match map.layers[layer].name.as_str() {
                    "rubble" => Some(Cell::Rubble),
                    "water" => Some(Cell::Water),
                    "wood" => Some(Cell::Wood),
                    "crystal" => Some(Cell::Crystal),
                    "brambles" => Some(Cell::Brambles),
                    "fire" | "boss" | "exit" => None,
                    _ => continue,
                };
                let name = map.layers[layer].name.clone();
                map.layers[layer].visible = false;
                for ty in 0..rows {
                    for tx in 0..cols {
                        if map.cell(layer, tx as i32, ty as i32) == 0 {
                            continue;
                        }
                        map.set_cell(layer, tx as i32, ty as i32, 0);
                        if let Some(kind) = kind {
                            cells[at(tx, ty)] = kind;
                        } else if name == "fire" {
                            fuses.push(Fuse { at: corner(tx, ty) + Vec2::splat(TILE as f32 * 0.5), room: number, lit: false });
                        } else if name == "boss" {
                            // A boss stands with its feet on the bottom of its cell.
                            bosses.push(corner(tx, ty) + Vec2::new(TILE as f32 * 0.5, TILE as f32));
                        } else {
                            exit_min = exit_min.min(corner(tx, ty));
                            exit_max = exit_max.max(corner(tx, ty) + Vec2::splat(TILE as f32));
                        }
                    }
                }
            }
            // Water does not see tiles: it would run straight through the room's floor. So
            // every solid tile gets rock behind it in the terrain: bedrock, which the pick
            // cannot dig. It is never seen, because the ground is drawn in front of the terrain.
            for ty in 0..rows {
                for tx in 0..cols {
                    if map.solid_at(tx as i32, ty as i32) {
                        cells[at(tx, ty)] = Cell::Solid;
                    }
                }
            }
            // The hero comes into a room where the map has its "player" object.
            let start = map.objects.iter().find(|o| o.class == "player").map_or(origin, |o| o.pos + Vec2::new(o.size.x * 0.5, o.size.y));
            rooms.push(Room { min: origin, max: origin + size, exit: (exit_min, exit_max), start, deep });
            objects.extend(map.objects.iter().cloned().map(|o| (number, o)));
        }

        // Dug rock can be put back when time is turned back: remember this many changed pixels.
        ctx.sim.world.keep_edits(1 << 16);

        // The rubble, the water, the wood and the crystal become destructible terrain.
        let terrain = ctx.sim.world.create_terrain(world.x as u32, world.y as u32, Vec2::ZERO, L_RUBBLE);
        lay_terrain(terrain, &cells, world_cols);
        // Wood that burns throws sparks, and live water arcs.
        (terrain.fire.sparks, terrain.fire.spark_kind) = (0.03, K_SPARK);
        (terrain.current.arcs, terrain.current.arc_kind) = (0.25, K_SPARK);
        // The brambles are grass that the pick cannot cut: only fire clears them.
        let grass = *terrain.material_def(Material::Grass);
        terrain.redefine_material(Material::Grass, MaterialDef { hardness: 255, ..grass });

        // The door: an arch that glows.
        let s_door = gfx.sprite_from_rows(
            &[
                "....bbbbbbbb....",
                "..bbccccccccbb..",
                ".bccwwwwwwwwccb.",
                ".bcwwwwwwwwwwcb.",
                "bccwwwwwwwwwwccb",
                "bcwwwwwwwwwwwwcb",
                "bcwwwwwwwwwwwwcb",
                "bcwwwwwwwwwwwwcb",
                "bcwwwwwwwwwwwwcb",
                "bcwwwwwwwwwwwwcb",
                "bcwwwwwwwwwwwwcb",
                "bcwwwwwwwwwwwwcb",
                "bcwwwwwwwwwwwwcb",
                "bcwwwwwwwwwwwwcb",
                "bcwwwwwwwwwwwwcb",
                "bcwwwwwwwwwwwwcb",
            ],
            &[('b', 0x24509a), ('c', 0x3a86d6), ('w', 0xb5ecf7)],
            (8, 16),
        );
        let s_title = title_sprite(gfx, "LANTERN DEEP");

        ctx.assets.load_sheet(gfx, "player", "assets/player.aseprite", Pivot::BottomCenter).expect("player sprite");
        ctx.assets.load_sheet(gfx, "slime", "assets/slime.aseprite", Pivot::At(8, 12)).expect("slime sprite");
        ctx.assets.load_sheet(gfx, "bat", "assets/bat.aseprite", Pivot::BottomCenter).expect("bat sprite");
        // The warden has no file: its two frames are drawn here, like the door.
        let warden = [('#', 0x152a54), ('b', 0x24509a), ('c', 0x3a86d6), ('w', 0xb5ecf7), ('e', 0xfdf07a), ('m', 0x0b0d1a)];
        let stands = gfx.sprite_from_rows(&WARDEN, &warden, (10, 17));
        let mut crouched = WARDEN;
        crouched.copy_within(0..12, 1);
        crouched[0] = "....................";
        let crouches = gfx.sprite_from_rows(&crouched, &warden, (10, 17));
        let sheet = SpriteSheet { frames: vec![stands, crouches], durations_ms: vec![520, 260], size: (20, 17), ..Default::default() };
        ctx.assets.add_sheet("boss", sheet);
        // The sword: at rest, and a swing of three frames.
        let steel = [('w', 0xcdd6e3), ('l', 0x6d7a99), ('g', 0xf9b83a), ('h', 0x5c3a22), ('p', 0xd9b877), ('a', 0xb5ecf7)];
        let frames = SWORD.iter().map(|rows| gfx.sprite_from_rows(rows, &steel, (4, 10))).collect();
        let tags = vec![voidlith::assets::Tag { name: "rest".into(), from: 0, to: 0, ..Default::default() }, voidlith::assets::Tag { name: "swing".into(), from: 1, to: 3, ..Default::default() }];
        let sheet = SpriteSheet { frames, durations_ms: vec![1000, 50, 50, 100], tags, size: (16, 16), ..Default::default() };
        ctx.assets.add_sheet("sword", sheet);
        for name in ["hero", "sword", "slime", "bat", "boss"] {
            ctx.scripts.load_file(name, format!("assets/scripts/{name}.luau")).expect("behaviour script");
        }
        // Scripts and art reload while the game runs; rooms use `load_tiled` directly so
        // they are not watched (a reloaded map would bring rubble and exit layers back).
        ctx.hot_reload.enabled = true;

        // Objects in the maps decide who lives where: an object's class is the name of a
        // sprite sheet. Nobody is there yet: they come when play begins. The first room's
        // object called "player" is the hero; in the other rooms it only marks where the
        // hero comes in.
        let (mut spawns, mut torches, mut zappers) = (Vec::new(), Vec::new(), Vec::new());
        for (room, o) in &objects {
            match o.class.as_str() {
                "zapper" => zappers.push(Zapper { at: o.center(), room: *room }),
                "torch" => {
                    let hex = o.text("color").and_then(|c| u32::from_str_radix(c, 16).ok()).unwrap_or(0xffffff);
                    torches.push(Torch { pos: o.center(), radius: o.number("radius", 60.0) as f32, color: Color::hex(hex), room: *room });
                }
                "player" if *room > 0 => {}
                class if ctx.assets.find(class).is_some() => spawns.push((class.to_string(), o.pos + Vec2::new(o.size.x * 0.5, o.size.y))),
                _ => {}
            }
        }
        // A boss stands where a cell of a "boss" layer was painted.
        spawns.extend(bosses.into_iter().map(|feet| ("boss".to_string(), feet)));
        // The camera is where it will be when play begins, so that leaving the title moves nothing.
        let half = ctx.gfx.virtual_size() * 0.5;
        let cam = (rooms[0].start + CAM_ABOVE).clamp(rooms[0].min + half, rooms[0].max - half);
        let (rooms_min, rooms_max) = (rooms[0].min, rooms[0].max);
        // The cave rings: the engine measures the space around the hero and sets the
        // reverb from it, more in the open cave than in a tunnel dug through rubble.
        ctx.audio.hearing.reverb = true;
        // The door hums. The hum has a place: it is heard from where the hero is, louder
        // from near, and dull while there is rubble in the way.
        // Until there is a hero, the cave is heard from where the hero will stand.
        ctx.audio.set_listener(rooms[0].start - Vec2::new(0.0, 6.0));
        // The weather's cycle is driven in `update`, a state at a time, held: the climate
        // only gives each state its readings.
        ctx.weather.set_climate(Climate::temperate());
        let exit = rooms[0].exit;
        let hum = ctx.audio.play_at(Play::new(&hum()).looped(true).volume(0.7), (exit.0 + exit.1) * 0.5);
        let has_save = has_valid_save(save_path.as_deref());
        let game = Cave {
            lit_for: LitFor(Some(0)),
            phase: Phase::Title,
            started_at: 0,
            paused_for: 0,
            player: None,
            cells: cells.into(),
            world_cols,
            spawns: spawns.into(),
            torches,
            rooms,
            room: 0,
            pending: None,
            pause: None,
            health: HERO_HEALTH,
            small,
            health_width,
            s_pip,
            fuses,
            exit,
            shut: false,
            won_at: None,
            cam: Camera::new(ctx.gfx.virtual_size(), cam).dead_zone(CAM_DEAD_ZONE).bounds(rooms_min, rooms_max).pixel_snap(true),
            hum,
            enemies: 0,
            last_error: String::new(),
            tick: 0,
            s_door,
            s_title,
            wet: false,
            splashes: 0,
            zappers,
            last_zap: 0,
            save_path: std::sync::Arc::new(save_path),
            has_save,
            menu_style,
            title_menu: MenuState::new(),
            pause_menu: MenuState::new(),
            options_menu: MenuState::new(),
            options_open: false,
            options,
            save_notice: String::new(),
            save_notice_ok: false,
            save_notice_ticks: 0,
            awaiting_save_result: false,
            awaiting_load_result: false,
            hum_dirty: false,
        };
        ctx.tuning.leave_out_of_save(&["ambient", "gi"]);
        ctx.load_tuning(TUNING);
        game
    }
}

impl Game for Cave {
    fn update(&mut self, ctx: &mut Ctx) {
        self.tick = ctx.time.tick;
        self.health_width = ctx.gfx.font(self.small).width(ctx.tr_raw("hud.health"));
        if (self.awaiting_save_result || self.awaiting_load_result)
            && let Some(res) = ctx.last_save_result()
        {
            let was_load = self.awaiting_load_result;
            self.awaiting_save_result = false;
            self.awaiting_load_result = false;
            self.save_notice_ticks = 150;
            self.save_notice.clear();
            match res {
                Ok(_) => {
                    self.save_notice_ok = true;
                    self.save_notice.push_str(ctx.tr_raw(if was_load { "save.loaded" } else { "save.saved" }));
                    self.has_save = has_valid_save(self.save_path.as_deref());
                }
                Err(e) => {
                    self.save_notice_ok = false;
                    self.save_notice.push_str(ctx.tr_raw(if was_load { "save.load_failed" } else { "save.failed" }));
                    self.save_notice.push_str(": ");
                    self.save_notice.push_str(e);
                }
            }
        }
        if self.save_notice_ticks > 0 {
            self.save_notice_ticks -= 1;
            if self.save_notice_ticks == 0 {
                self.save_notice.clear();
            }
        }
        if ctx.input.key_pressed(Key::F1) {
            ctx.gfx.settings.show_stats = !ctx.gfx.settings.show_stats;
        }
        if ctx.input.key_pressed(Key::F2) {
            ctx.gfx.settings.buffer_view = ctx.gfx.settings.buffer_view.next();
        }
        // The pause screen: while it is open nothing else here runs, and its ticks are not play.
        if ctx.time.world_paused() {
            self.paused_for += 1;
        }
        if self.paused(ctx) {
            return;
        }
        // Pressing the rewind turns time back from the next tick, for as long as it is held
        // and there is time to go back through; `while_rewinding` lets go of it. Only a
        // press starts it, so one that stopped where play began does not start again while
        // the key is still down.
        if self.phase == Phase::Play && self.pending.is_none() && !ctx.fx.transition_running() && ctx.input.pressed("rewind") && self.can_go_back(ctx) {
            ctx.time.set_rewind_speed(REWIND_SPEED);
            ctx.time.rewinding(true);
        }
        // The title menu and Options screen run on Menu Kit; the end screen waits for jump.
        // At the title the camera rests where play will begin.
        let mut came_in = self.phase == Phase::Title;
        if self.phase == Phase::Title && self.pending.is_none() {
            if self.options_open {
                self.update_options(ctx);
            } else {
                let (cont, new_game, open_options, quit) = {
                    let mut m = Menu::column(TITLE_MENU_RECT, &self.menu_style, &mut self.title_menu, ctx.input);
                    let cont = self.has_save && m.button("title.continue");
                    let new_game = m.button("title.new_game");
                    let open_options = m.button("title.options");
                    let quit = m.button("title.quit");
                    (cont, new_game, open_options, quit)
                };
                if cont {
                    if let Some(path) = self.save_path.as_ref() {
                        ctx.load_game(path.clone());
                        self.awaiting_load_result = true;
                    }
                } else if new_game {
                    self.fade_to(ctx, Pending::Begin { again: false });
                } else if open_options {
                    self.open_options(ctx);
                } else if quit {
                    ctx.time.quit();
                }
            }
        } else if self.phase == Phase::End && self.pending.is_none() && ctx.input.pressed("jump") && self.won_at.is_some_and(|won| self.tick >= won + AGAIN_AFTER) {
            self.fade_to(ctx, Pending::Begin { again: true });
        }
        // The enemies of the room the hero is in.
        let enemy = ctx.actors.tag("enemy");
        let in_room = |actors: &Actors, room: &Room| actors.iter().filter(|(_, a)| a.tags & enemy != 0 && a.pos.x >= room.min.x && a.pos.x < room.max.x).count();
        // The fade has covered the picture: what waited for it happens now, unseen.
        if ctx.fx.transition_half_way() {
            match self.pending.take() {
                Some(Pending::Begin { again }) => {
                    self.begin(ctx, again);
                    came_in = true;
                }
                Some(Pending::Title) => {}
                Some(Pending::Door) => {
                    // The hero is put where the next room begins.
                    self.room += 1;
                    let next = self.rooms[self.room].clone();
                    self.exit = next.exit;
                    self.place_hero(ctx, next.start);
                    came_in = true;
                    ctx.impact(Impact::at(next.start - Vec2::new(0.0, 6.0)).power(0.5).color(Color::hex(0xb5ecf7)).hitstop(0));
                    ctx.audio.set_position(self.hum, (next.exit.0 + next.exit.1) * 0.5);
                    self.enemies = in_room(&ctx.actors, &next);
                }
                None => {}
            }
        }
        let room = self.rooms[self.room].clone();
        let enemies = in_room(&ctx.actors, &room);
        // One enemy fewer than last tick: it went with a pop.
        if enemies < self.enemies
            && let Some(pop) = ctx.audio.sound("pop").cloned()
        {
            ctx.audio.play(&pop);
        }
        self.enemies = enemies;
        if let Some(e) = ctx.scripts.take_errors().pop() {
            self.last_error = e;
        }

        let mut followed = false;
        // The hero's script keeps its health in the actor's `health`.
        if let Some(a) = self.player.and_then(|id| ctx.actors.get(id)) {
            self.health = a.health;
        }
        let hero = self.player.and_then(|id| ctx.actors.get(id)).map(|p| (p.pos, p.bounds()));
        if let Some((pos, (min, max))) = hero {
            // Out of health, the hero's script takes it back to where the game began. If
            // that is not in this room, it starts this room again instead.
            if pos.x < room.min.x || pos.x >= room.max.x {
                self.place_hero(ctx, room.start);
                came_in = true;
            }
            // Sounds with a place are heard from where the hero stands.
            ctx.audio.set_listener((min + max) * 0.5);
            // The hero ignores liquid and falls through water. The game makes it
            // felt: going in or coming out, there is a splash.
            let wet = ctx.world.terrain.as_ref().is_some_and(|t| t.liquid((min + max) * 0.5));
            if wet != self.wet {
                self.wet = wet;
                self.splashes += wet as u32;
                if let Some(splash) = ctx.audio.sound("splash").cloned() {
                    ctx.audio.play(Play::new(&splash).volume(if wet { 0.7 } else { 0.4 }));
                }
                for n in 0..10 {
                    let side = n as f32 / 9.0 * 2.0 - 1.0;
                    ctx.gfx.particles.spawn(Spawn { pos: Vec2::new(pos.x + side * 4.0, min.y + 2.0), vel: Vec2::new(side * 0.9, -1.6 - (n % 3) as f32 * 0.4), rgb: [0xb5, 0xec, 0xf7], life: 40.0, kind: K_DROP });
                }
            }
            // A zapper discharges into its water every two seconds while the hero is in its room.
            if self.tick.is_multiple_of(ZAP_EVERY) && self.zappers.iter().any(|z| z.room == self.room) {
                self.last_zap = self.tick;
                if let Some(terrain) = &mut ctx.world.terrain {
                    for z in self.zappers.iter().filter(|z| z.room == self.room) {
                        terrain.discharge(z.at, ZAP_STRENGTH);
                    }
                }
                if let (Some(zap), Some(z)) = (ctx.audio.sound("zap").cloned(), self.zappers.iter().find(|z| z.room == self.room)) {
                    ctx.audio.play_at(Play::new(&zap).volume(0.8), z.at);
                }
            }
            // Wood catches fire behind the hero: three tiles after it has gone by a fuse.
            for fuse in &mut self.fuses {
                if fuse.room == self.room && !fuse.lit && pos.x > fuse.at.x + 24.0 {
                    fuse.lit = true;
                    if let Some(terrain) = &mut ctx.world.terrain {
                        terrain.ignite_circle(fuse.at, 5.0);
                    }
                }
            }
            self.cam.bounds = Some((room.min, room.max));
            self.cam.follow(pos + CAM_ABOVE, None);
            followed = true;
            // Through the door: the room is done.
            let inside = min.x < self.exit.1.x && max.x > self.exit.0.x && min.y < self.exit.1.y && max.y > self.exit.0.y;
            if inside && !self.shut && self.won_at.is_none() && self.pending.is_none() {
                if let Some(chime) = ctx.audio.sound("door").cloned() {
                    ctx.audio.play(Play::new(&chime).volume(0.8));
                }
                if self.room + 1 < self.rooms.len() {
                    // The door leads to the next room: the picture fades out, and the hero
                    // goes through while it is dark.
                    self.fade_to(ctx, Pending::Door);
                } else {
                    // The last door is the way out: the hero goes through it and is gone
                    // in a rush of light, and the game is at its end.
                    (self.won_at, self.phase) = (Some(self.tick), Phase::End);
                    if let Some(hero) = self.player.take() {
                        ctx.actors.despawn(hero);
                    }
                    for n in 0..16 {
                        let side = n as f32 / 15.0 * 2.0 - 1.0;
                        ctx.gfx.particles.spawn(Spawn { pos: Vec2::new(pos.x + side * 3.0, max.y - (n % 4) as f32 * 3.0), vel: Vec2::new(side * 0.5, -0.8 - (n % 3) as f32 * 0.5), rgb: [0xb5, 0xec, 0xf7], life: 50.0, kind: K_SPARK });
                    }
                    let door = (self.exit.0 + self.exit.1) * 0.5;
                    ctx.impact(Impact::at(door).power(0.8).color(Color::hex(0xb5ecf7)).hitstop(0));
                    // The cave's tune gives way to another over a second and a half.
                    if let Some(won) = ctx.audio.sound("won").cloned() {
                        ctx.audio.cross_fade(Play::new(&won).volume(0.5), 1.5);
                    }
                }
            }
        }
        // A door is shut while a boss is alive in its room.
        let room = &self.rooms[self.room];
        let boss = ctx.actors.tag("boss");
        self.shut = ctx.actors.iter().any(|(_, a)| a.tags & boss != 0 && a.pos.x >= room.min.x && a.pos.x < room.max.x);
        // The weather is over the rooms open to the sky, at the stage its cycle has got to;
        // the deep rooms are under the hill, and it is turned off there.
        let deep = room.deep;
        if deep {
            if ctx.weather.is_on() {
                ctx.weather.off();
            }
        } else {
            let (state, blend) = weather_stage(self.played(self.tick));
            if !ctx.weather.is_on() || ctx.weather.state() != state {
                let ticks = if ctx.weather.is_on() { blend } else { WEATHER_RETURNS };
                ctx.weather.force(state, ticks);
                ctx.weather.hold(true);
            }
        }
        // The hillside runs a day: a sun and a moon cross its sky, and the sky follows them.
        // The other rooms have no day clock (and the deep ones no weather at all).
        if self.room == HILLSIDE {
            if came_in || ctx.weather.time_of_day().is_none() {
                ctx.weather.set_day(0.2, HILLSIDE_DAY);
            }
        } else if ctx.weather.time_of_day().is_some() {
            ctx.weather.day_off();
        }
        // How the room is lit. A deep room is dark, and what glows in it lights it. It is set
        // when the room changes, not every tick, so that the tuning panel's changes stay.
        if self.lit_for.0 != Some(self.room) {
            self.lit_for.0 = Some(self.room);
            self.hum_dirty = false;
            ctx.gfx.settings.gi = if room.deep { Gi::radiance_cascades() } else { Gi::Off };
            ctx.gfx.settings.ambient = if room.deep { Color::linear(0.035, 0.04, 0.07) } else { Color::linear(0.2, 0.22, 0.38) };
            ctx.audio.set_position(self.hum, (self.exit.0 + self.exit.1) * 0.5);
        } else if self.hum_dirty {
            self.hum_dirty = false;
            ctx.audio.set_position(self.hum, (self.exit.0 + self.exit.1) * 0.5);
        }
        // The camera stays inside the room, and does not sweep across to a room just come into.
        self.cam.bounds = Some((room.min, room.max));
        if came_in {
            self.cam.cut(room.start + CAM_ABOVE, None);
        } else if !followed {
            self.cam.hold();
        }
        // Lightning falls, and rain is looked at, round what the camera shows.
        if !deep {
            ctx.weather.set_focus(self.cam.center());
        }
    }

    /// Time goes back while the rewind is held, and play goes on from the moment shown once
    /// it is let go.
    fn while_rewinding(&mut self, ctx: &mut Ctx) {
        if !ctx.input.down("rewind") || !self.can_go_back(ctx) {
            ctx.time.rewinding(false);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(self.cam.at(frame.alpha()));
        // Time going back: the picture sinks into blue and says so.
        if frame.rewinding() {
            frame.transition(TransitionLook { fade: 0.3, color: Color::hex(0x24509a), ..TransitionLook::NONE });
            if self.tick % 20 < 14 {
                let msg = frame.locale().get("hud.rewind");
                frame.ui_text(Vec2::new(317.0 - msg.len() as f32 * 4.0, 20.0), msg, Color::hex(0xfdf07a));
            }
        }
        // The pause screen dims the picture and coarsens it, a little at a time.
        let dim = self.pause_amount(self.tick as f32 + frame.alpha());
        if dim > 0.0 {
            frame.transition(TransitionLook { fade: 0.6 * dim, mosaic: 1.0 + (3.0 * dim).round(), ..TransitionLook::NONE });
        }
        let time = self.tick as f32 / 60.0;
        let (reach, glow) = (frame.tune("torch.reach", 20.0, 0.0..=120.0), frame.tune("torch.intensity", 1.5, 0.0..=4.0));
        for t in self.torches.iter().filter(|t| t.room == self.room) {
            let flicker = 1.0 + 0.08 * (time * 11.0 + t.pos.x).sin();
            frame.light(Light::point(t.pos, t.radius + reach).color(t.color).intensity(glow * flicker));
        }
        // A zapper glows brighter as its next discharge comes, and flashes with it.
        for z in self.zappers.iter().filter(|z| z.room == self.room && self.phase == Phase::Play) {
            let since = self.tick.saturating_sub(self.last_zap);
            let charge = (since % ZAP_EVERY) as f32 / ZAP_EVERY as f32;
            let flash = if since < 8 { 2.5 } else { 0.0 };
            frame.light(Light::point(z.at - Vec2::new(0.0, 6.0), 50.0).color(Color::hex(0xb5ecf7)).intensity(0.3 + charge * charge * 1.2 + flash));
        }
        // The door stands on the floor of the exit and lights what is near it.
        let foot = Vec2::new((self.exit.0.x + self.exit.1.x) * 0.5, self.exit.1.y);
        // A shut door is dark: it lights up when the boss of its room is gone.
        if self.shut {
            frame.sprite(self.s_door, foot).layer(L_DOOR).tint(Color::hex(0x495273));
        } else {
            frame.sprite(self.s_door, foot).layer(L_DOOR).unlit().emissive(0.7);
            let (radius, glow, colour) = (frame.tune("door.radius", 70.0, 10.0..=200.0), frame.tune("door.intensity", 1.2, 0.0..=4.0), frame.tune_color("door.color", Color::hex(0x6fc3f0)));
            frame.light(Light::point(foot - Vec2::new(0.0, 8.0), radius).color(colour).intensity(glow + 0.2 * (time * 3.0).sin()));
        }

        use std::fmt::Write;
        let mut line = voidlith::gfx::frame::StackStr::<64>::new();
        let shown = self.played(self.won_at.unwrap_or(self.tick));
        // Prompts name the keys, or the pad's buttons once the player picks up a pad.
        let centred = |text: &str, y: f32| Vec2::new(160.0 - text.len() as f32 * 2.0, y);
        match self.phase {
            Phase::Title => {
                if self.options_open {
                    self.draw_options(frame);
                } else {
                    frame.ui_sprite(self.s_title, Vec2::new(53.0, 48.0));
                    let locale = frame.locale();
                    let l_continue = locale.get("title.continue");
                    let l_new_game = locale.get("title.new_game");
                    let l_options = locale.get("title.options");
                    let l_quit = locale.get("title.quit");
                    {
                        let mut m = frame.menu_column(TITLE_MENU_RECT, &self.menu_style, &self.title_menu);
                        if self.has_save {
                            m.button(l_continue);
                        }
                        m.button(l_new_game);
                        m.button(l_options);
                        m.button(l_quit);
                    }
                    if !self.save_notice.is_empty() {
                        let colour = if self.save_notice_ok { 0x9bd14f } else { 0xd1401f };
                        frame.ui_text_box(self.small, Vec2::new(0.0, 134.0), 320.0, Align::Center, &self.save_notice).tint(Color::hex(colour));
                    }
                }
            }
            Phase::Play => {
                let locale = frame.locale();
                let _ = write!(line, "{} {}.{}  {} {}", locale.get("hud.time"), shown / 60, shown % 60 / 6, locale.get("hud.enemies"), self.enemies);
                if !self.rooms[self.room].deep {
                    let sky = match weather_stage(self.played(self.tick)).0 {
                        WeatherState::Clear => locale.get("hud.weather.clear"),
                        WeatherState::Cloudy => locale.get("hud.weather.cloudy"),
                        WeatherState::Rain => locale.get("hud.weather.rain"),
                        WeatherState::Storm => locale.get("hud.weather.storm"),
                    };
                    let _ = write!(line, "  {sky}");
                }
                frame.ui_text(Vec2::new(3.0, 3.0), line.as_str(), Color::hex(0xcdd6e3));
                // The hero's health, in the font with lower case, and a pip for each point.
                let health_label = locale.get("hud.health");
                frame.ui_text_in(self.small, Vec2::new(3.0, 10.0), health_label).tint(Color::hex(0xcdd6e3));
                for n in 0..HERO_HEALTH as u32 {
                    let full = (n as f32) < self.health;
                    frame.ui_sprite(self.s_pip[!full as usize], Vec2::new(3.0 + self.health_width + 4.0 + n as f32 * 7.0, 11.0));
                }
                if self.shut {
                    let msg = locale.get("hud.warden_bars_door");
                    frame.ui_text(Vec2::new(317.0 - msg.len() as f32 * 4.0, 3.0), msg, Color::hex(0x6fc3f0));
                }
            }
            Phase::End => {
                let title = frame.locale().get("end.title");
                frame.ui_text(centred(title, 60.0), title, Color::hex(0xfdf07a));
                let mut sec = voidlith::gfx::frame::StackStr::<16>::new();
                let mut tenths = voidlith::gfx::frame::StackStr::<4>::new();
                let _ = write!(sec, "{}", shown / 60);
                let _ = write!(tenths, "{}", shown % 60 / 6);
                let mut time_buf = voidlith::gfx::frame::StackStr::<64>::new();
                frame.write_tr("end.time", &[("sec", sec.as_str()), ("tenths", tenths.as_str())], &mut time_buf);
                frame.ui_text(centred(time_buf.as_str(), 70.0), time_buf.as_str(), Color::hex(0xcdd6e3));
                if self.won_at.is_some_and(|won| self.tick >= won + AGAIN_AFTER) {
                    let mut press_buf = voidlith::gfx::frame::StackStr::<96>::new();
                    let press = frame.input().hint_into(frame.locale().get("end.again"), &mut press_buf);
                    frame.ui_text(centred(press, 88.0), press, Color::hex(0xcdd6e3));
                }
            }
        }
        // The pause screen and its Options sub-screen, built exclusively on Menu Kit + Localization.
        if self.pause.is_some_and(|m| m.closing.is_none()) && self.pending != Some(Pending::Title) {
            if self.options_open {
                self.draw_options(frame);
            } else {
                let locale = frame.locale();
                let heading = locale.get("pause.heading");
                let l_resume = locale.get("pause.resume");
                let l_save = locale.get("pause.save");
                let l_options = locale.get("pause.options");
                let l_title = locale.get("pause.title");
                let l_quit = locale.get("pause.quit");
                {
                    let mut m = frame.menu_column(PAUSE_MENU_RECT, &self.menu_style, &self.pause_menu);
                    m.heading(heading);
                    m.button(l_resume);
                    m.button(l_save);
                    m.button(l_options);
                    m.button(l_title);
                    m.button(l_quit);
                }
                if !self.save_notice.is_empty() {
                    let colour = if self.save_notice_ok { 0x9bd14f } else { 0xd1401f };
                    frame.ui_text_box(self.small, Vec2::new(0.0, 128.0), 320.0, Align::Center, &self.save_notice).tint(Color::hex(colour));
                }
            }
        }
        // The debug keys have no buttons on a pad, so a pad player is not shown them.
        let mut keys = voidlith::gfx::frame::StackStr::<160>::new();
        {
            let locale = frame.locale();
            frame.input().write_hint(locale.get("hud.controls"), &mut keys);
            if frame.input().device() == InputDevice::Keyboard {
                let _ = keys.write_str(locale.get("hud.controls_debug"));
            }
        }
        frame.ui_text(Vec2::new(3.0, 173.0), keys.as_str(), Color::hex(0x6d7a99));
        if !self.last_error.is_empty() {
            let shown = &self.last_error[..self.last_error.len().min(78)];
            frame.ui_text(Vec2::new(3.0, 20.0), shown, Color::hex(0xd1401f));
        }
    }

    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        let dto = CaveSave {
            phase: self.phase,
            started_at: self.started_at,
            paused_for: self.paused_for,
            player: self.player.map(ActorId::to_number),
            room: self.room,
            pending: self.pending,
            pause: self.pause,
            pause_choice: self.pause_menu.focus(),
            health: self.health,
            fuses_lit: self.fuses.iter().map(|f| f.lit).collect(),
            exit: (self.exit.0.into(), self.exit.1.into()),
            shut: self.shut,
            won_at: self.won_at,
            cam: self.cam,
            enemies: self.enemies,
            tick: self.tick,
            wet: self.wet,
            splashes: self.splashes,
            last_zap: self.last_zap,
        };
        Ok(Some(voidlith::save::to_json(&dto)?))
    }

    fn load_state(&mut self, game_version: &str, bytes: &[u8]) -> Result<(), String> {
        if !game_version.is_empty() && game_version != SAVE_VERSION {
            return Err(format!("unsupported Lantern Deep save version '{game_version}' (expected '{SAVE_VERSION}')"));
        }
        let dto: CaveSave = voidlith::save::from_json(bytes)?;
        if dto.room >= self.rooms.len() {
            return Err(format!("save room {} is out of range ({} rooms)", dto.room, self.rooms.len()));
        }
        if dto.fuses_lit.len() != self.fuses.len() {
            return Err(format!("save fuse count {} does not match {} fuses", dto.fuses_lit.len(), self.fuses.len()));
        }
        if dto.pause.is_some() && dto.pause_choice >= PAUSE_MENU_COUNT {
            return Err("save pause menu choice is out of range".into());
        }
        // Keep restored `gi` and `ambient` settings intact; only reposition the door hum voice.
        self.lit_for = LitFor(Some(dto.room));
        self.hum_dirty = true;
        self.phase = dto.phase;
        self.started_at = dto.started_at;
        self.paused_for = dto.paused_for;
        self.player = dto.player.map(ActorId::from_number);
        self.room = dto.room;
        self.pending = dto.pending;
        self.pause = dto.pause;
        self.pause_menu.reset();
        self.pause_menu.set_focus(dto.pause_choice);
        self.options_open = false;
        self.health = dto.health;
        for (fuse, lit) in self.fuses.iter_mut().zip(dto.fuses_lit) {
            fuse.lit = lit;
        }
        self.exit = (dto.exit.0.into(), dto.exit.1.into());
        self.shut = dto.shut;
        self.won_at = dto.won_at;
        self.cam = dto.cam;
        self.enemies = dto.enemies;
        self.tick = dto.tick;
        self.wet = dto.wet;
        self.splashes = dto.splashes;
        self.last_zap = dto.last_zap;
        self.last_error.clear();
        self.save_notice.clear();
        self.save_notice_ok = false;
        self.save_notice_ticks = 0;
        self.awaiting_save_result = false;
        self.awaiting_load_result = false;
        Ok(())
    }
}

impl Cave {
    /// Starts play in the first room: from the title, or again from the end. Again, the
    /// world is first made as it was: nobody is left in it, and the terrain is made from
    /// the maps once more, so that what was dug, burnt and spilt is whole.
    /// Whether a step back from the moment shown stays in this play: not before the tick
    /// play began, which would land on the title (or, after playing again, on a world the
    /// terrain cannot be turned back to), and only while the ring has that far to go.
    fn can_go_back(&self, ctx: &Ctx) -> bool {
        let step = REWIND_SPEED as u64;
        ctx.time.rewind_range() > step && ctx.time.tick > self.started_at + step
    }

    /// Sets the save file path used by pause-menu "Save" and title-screen "Continue", and
    /// refreshes `has_save` via `voidlith::save::peek_header`.
    pub fn set_save_path(&mut self, path: impl Into<PathBuf>) {
        let path = path.into();
        self.has_save = has_valid_save(Some(&path));
        self.title_menu.reset();
        self.save_path = std::sync::Arc::new(Some(path));
    }

    fn open_options(&mut self, ctx: &Ctx) {
        self.options_open = true;
        self.options_menu.reset();
        self.options = OptionsView::from_ctx(ctx);
    }

    /// Drives the **Menu Kit** Options screen (reachable from both Title and Pause), writing
    /// changed preferences through `ctx.prefs_mut()`, `ctx.set_language()`, and
    /// `ctx.persist_rebind()`. Steady-state idle frames allocate zero heap bytes.
    fn update_options(&mut self, ctx: &mut Ctx) {
        self.options = OptionsView::from_ctx(ctx);
        let device = ctx.input.device();
        let jump_slot = rebind_slot("jump", device);
        let dig_slot = rebind_slot("dig", device);
        let attack_slot = rebind_slot("attack", device);
        let rewind_slot = rebind_slot("rewind", device);

        let (
            master_changed,
            music_changed,
            sfx_changed,
            jump_out,
            dig_out,
            attack_out,
            rewind_out,
            window_changed,
            vsync_changed,
            lang_changed,
            flashes_changed,
            shake_changed,
            reset_clicked,
            close,
        ) = {
            let mut m = Menu::column(OPTIONS_MENU_RECT, &self.menu_style, &mut self.options_menu, ctx.input);
            m.heading("options.heading");
            let master_changed = m.slider("options.master", &mut self.options.master, 0.0, 1.0, VOLUME_STEP);
            let music_changed = m.slider("options.music", &mut self.options.music, 0.0, 1.0, VOLUME_STEP);
            let sfx_changed = m.slider("options.sfx", &mut self.options.sfx, 0.0, 1.0, VOLUME_STEP);
            let jump_out = m.key_capture("options.jump", "jump", jump_slot);
            let dig_out = m.key_capture("options.dig", "dig", dig_slot);
            let attack_out = m.key_capture("options.attack", "attack", attack_slot);
            let rewind_out = m.key_capture("options.rewind", "rewind", rewind_slot);
            let window_changed = m.choice("options.window", &["options.windowed", "options.fullscreen"], &mut self.options.window_mode);
            let vsync_changed = m.toggle("options.vsync", &mut self.options.vsync);
            let lang_changed = m.choice("options.language", &["lang.en", "lang.de"], &mut self.options.language);
            let flashes_changed = m.toggle("options.reduce_flashes", &mut self.options.reduce_flashes);
            let shake_changed = m.slider("options.shake_scale", &mut self.options.shake_scale, 0.0, 1.0, SHAKE_STEP);
            let (reset_clicked, back_clicked) = m.inline_row(2, |row| (row.button("options.reset"), row.button("options.back")));
            let close = back_clicked || m.back_pressed();
            (
                master_changed,
                music_changed,
                sfx_changed,
                jump_out,
                dig_out,
                attack_out,
                rewind_out,
                window_changed,
                vsync_changed,
                lang_changed,
                flashes_changed,
                shake_changed,
                reset_clicked,
                close,
            )
        };

        if master_changed || music_changed || sfx_changed || window_changed || vsync_changed || flashes_changed || shake_changed {
            let mut prefs = ctx.prefs_mut();
            if master_changed {
                prefs.set_master_volume(self.options.master);
            }
            if music_changed {
                prefs.set_bus_volume(Bus::Music, self.options.music);
            }
            if sfx_changed {
                prefs.set_bus_volume(Bus::Effects, self.options.sfx);
            }
            if window_changed {
                let mode = if self.options.window_mode == 1 { WindowMode::Fullscreen } else { WindowMode::Windowed };
                prefs.set_window_mode(mode);
            }
            if vsync_changed {
                prefs.set_vsync(self.options.vsync);
            }
            if flashes_changed {
                prefs.set_reduce_flashes(self.options.reduce_flashes);
            }
            if shake_changed {
                prefs.set_shake_scale(self.options.shake_scale);
            }
        }
        if lang_changed {
            ctx.set_language(LANGUAGES[self.options.language]);
            self.health_width = ctx.gfx.font(self.small).width(ctx.tr_raw("hud.health"));
        }
        ctx.persist_rebind("jump", &jump_out);
        ctx.persist_rebind("dig", &dig_out);
        ctx.persist_rebind("attack", &attack_out);
        ctx.persist_rebind("rewind", &rewind_out);

        if reset_clicked {
            ctx.prefs_mut().reset_defaults();
            self.options = OptionsView::from_ctx(ctx);
            self.health_width = ctx.gfx.font(self.small).width(ctx.tr_raw("hud.health"));
        }
        if close {
            self.options_open = false;
        }
    }

    /// Draws the **Menu Kit** Options screen matching `update_options` row-for-row with zero
    /// heap allocations.
    fn draw_options(&self, frame: &mut Frame) {
        let device = frame.input().device();
        let locale = frame.locale();
        let l_head = locale.get("options.heading");
        let l_master = locale.get("options.master");
        let l_music = locale.get("options.music");
        let l_sfx = locale.get("options.sfx");
        let l_jump = locale.get("options.jump");
        let l_dig = locale.get("options.dig");
        let l_attack = locale.get("options.attack");
        let l_rewind = locale.get("options.rewind");
        let l_window = locale.get("options.window");
        let window_opts = [locale.get("options.windowed"), locale.get("options.fullscreen")];
        let l_vsync = locale.get("options.vsync");
        let l_language = locale.get("options.language");
        let lang_opts = [locale.get("lang.en"), locale.get("lang.de")];
        let l_flashes = locale.get("options.reduce_flashes");
        let l_shake = locale.get("options.shake_scale");
        let l_reset = locale.get("options.reset");
        let l_back = locale.get("options.back");

        let mut m = frame.menu_column(OPTIONS_MENU_RECT, &self.menu_style, &self.options_menu);
        m.heading(l_head);
        m.slider(l_master, self.options.master, 0.0, 1.0);
        m.slider(l_music, self.options.music, 0.0, 1.0);
        m.slider(l_sfx, self.options.sfx, 0.0, 1.0);
        m.key_capture(l_jump, "jump", rebind_slot("jump", device));
        m.key_capture(l_dig, "dig", rebind_slot("dig", device));
        m.key_capture(l_attack, "attack", rebind_slot("attack", device));
        m.key_capture(l_rewind, "rewind", rebind_slot("rewind", device));
        m.choice(l_window, &window_opts, self.options.window_mode);
        m.toggle(l_vsync, self.options.vsync);
        m.choice(l_language, &lang_opts, self.options.language);
        m.toggle(l_flashes, self.options.reduce_flashes);
        m.slider(l_shake, self.options.shake_scale, 0.0, 1.0);
        m.inline_row(2, |row| {
            row.button(l_reset);
            row.button(l_back);
        });
    }

    /// Opens the pause screen, runs it while it is open, and closes it. Returns whether the
    /// game is paused this tick, in which case `update` does nothing else.
    fn paused(&mut self, ctx: &mut Ctx) -> bool {
        let Some(mut menu) = self.pause else {
            // Escape or Start in play opens it, unless a fade is under way.
            if self.phase == Phase::Play && self.pending.is_none() && !ctx.fx.transition_running() && ctx.input.pressed("pause") && !(ctx.input.pad_down(PadButton::Select) && ctx.input.pad_down(PadButton::Start)) {
                self.pause = Some(PauseMenu { opened: self.tick, closing: None });
                self.pause_menu.reset();
                self.options_open = false;
                self.save_notice.clear();
                self.save_notice_ok = false;
                self.save_notice_ticks = 0;
                ctx.time.pause_world(true);
                ctx.audio.pause_bus(Bus::Music);
                ctx.audio.pause_bus(Bus::Effects);
                return true;
            }
            return false;
        };
        // After restoring a save captured while paused, re-apply room lighting, door hum position,
        // and paused audio buses immediately.
        if self.lit_for.0 != Some(self.room) {
            let room = &self.rooms[self.room];
            self.lit_for.0 = Some(self.room);
            ctx.gfx.settings.gi = if room.deep { Gi::radiance_cascades() } else { Gi::Off };
            ctx.gfx.settings.ambient = if room.deep { Color::linear(0.035, 0.04, 0.07) } else { Color::linear(0.2, 0.22, 0.38) };
            ctx.audio.set_position(self.hum, (self.exit.0 + self.exit.1) * 0.5);
            if menu.closing.is_none() && ctx.time.world_paused() {
                ctx.audio.pause_bus(Bus::Music);
                ctx.audio.pause_bus(Bus::Effects);
            }
        }
        // "Back to the title": when the fade has covered the picture, the world is made
        // again and the title shows, with the world going on and its sound back.
        if self.pending == Some(Pending::Title) {
            if ctx.fx.transition_half_way() {
                self.pending = None;
                self.pause = None;
                self.options_open = false;
                self.back_to_title(ctx);
                return false;
            }
            return true;
        }
        if let Some(at) = menu.closing {
            if self.tick >= at + PAUSE_TICKS {
                self.pause = None;
                ctx.time.pause_world(false);
                ctx.audio.resume_bus(Bus::Music);
                ctx.audio.resume_bus(Bus::Effects);
            }
            return true;
        }
        if self.options_open {
            self.update_options(ctx);
            self.pause = Some(menu);
            return true;
        }
        let (resume, save, open_options, to_title, quit, back) = {
            let mut m = Menu::column(PAUSE_MENU_RECT, &self.menu_style, &mut self.pause_menu, ctx.input);
            m.heading("pause.heading");
            let resume = m.button("pause.resume");
            let save = m.button("pause.save");
            let open_options = m.button("pause.options");
            let to_title = m.button("pause.title");
            let quit = m.button("pause.quit");
            let back = m.back_pressed();
            (resume, save, open_options, to_title, quit, back)
        };
        if open_options {
            self.open_options(ctx);
        } else if resume || back || ctx.input.pressed("pause") {
            menu.closing = Some(self.tick);
        } else if save {
            if let Some(path) = self.save_path.as_ref() {
                ctx.save_game(path.clone());
                self.awaiting_save_result = true;
            } else {
                self.save_notice.clear();
                self.save_notice_ok = false;
                self.save_notice.push_str(ctx.tr_raw("save.disabled"));
                self.save_notice_ticks = 150;
            }
        } else if to_title {
            // The fade runs on real time: game time stands still while the world is held.
            ctx.fx.transition(Transition::fade(FADE_TICKS)).unscaled();
            self.pending = Some(Pending::Title);
        } else if quit {
            ctx.time.quit();
        }
        self.pause = Some(menu);
        true
    }

    /// Ticks of play from when it began to the tick `at`, the pause screen left out.
    pub fn played(&self, at: u64) -> u64 {
        at.saturating_sub(self.started_at).saturating_sub(self.paused_for)
    }

    /// How dim the picture is for the pause screen, 0 to 1, at `t` ticks (fractional).
    fn pause_amount(&self, t: f32) -> f32 {
        let Some(menu) = self.pause else { return 0.0 };
        let since = |at: u64| ((t - at as f32) / PAUSE_TICKS as f32).clamp(0.0, 1.0);
        match menu.closing {
            Some(at) => 1.0 - since(at),
            None => since(menu.opened),
        }
    }

    /// The pause screen's "back to the title": everybody gone, the terrain made again, the
    /// world going on again with its sound, and the cave's tune from its start.
    fn back_to_title(&mut self, ctx: &mut Ctx) {
        self.reset_world(ctx);
        // The pause screen held the cave's tune, so it starts again with no cross-fade: two
        // copies of it out of step would rise and fall by several decibels as they crossed.
        if let Some(cave) = cave_tune(ctx) {
            ctx.audio.play_music(cave, 0.0);
        }
        ctx.time.pause_world(false);
        ctx.audio.resume_bus(Bus::Music);
        ctx.audio.resume_bus(Bus::Effects);
        self.player = None;
        (self.phase, self.won_at, self.room, self.health) = (Phase::Title, None, 0, HERO_HEALTH);
        self.has_save = has_valid_save(self.save_path.as_deref());
        self.title_menu.reset();
        self.options_open = false;
        let first = &self.rooms[0];
        (self.exit, self.shut) = (first.exit, false);
    }

    /// Takes every actor out of the world, lays the terrain again as it was at the start,
    /// and unlights the fuses.
    fn reset_world(&mut self, ctx: &mut Ctx) {
        loop {
            let Some(id) = ctx.actors.iter().next().map(|(id, _)| id) else { break };
            ctx.actors.despawn(id);
        }
        if let Some(terrain) = &mut ctx.world.terrain {
            lay_terrain(terrain, &self.cells, self.world_cols);
        }
        for fuse in &mut self.fuses {
            fuse.lit = false;
        }
    }

    /// Starts a fade, and notes what to do when it has covered the picture.
    fn fade_to(&mut self, ctx: &mut Ctx, then: Pending) {
        ctx.fx.transition(Transition::fade(FADE_TICKS));
        self.pending = Some(then);
    }

    fn begin(&mut self, ctx: &mut Ctx, again: bool) {
        if again {
            self.reset_world(ctx);
            // The cave's tune comes back over a second.
            if let Some(cave) = cave_tune(ctx) {
                ctx.audio.cross_fade(cave, 1.0);
            }
        }
        self.player = None;
        for (class, feet) in self.spawns.iter() {
            let Some(sheet) = ctx.assets.find(class) else { continue };
            let actor = Actor { sheet: Some(sheet), anim: ctx.assets.sheet(sheet).all(), ignores_liquid: true, ..Actor::at(*feet) };
            let id = ctx.spawn_scripted(if class == "player" { "hero" } else { class }, actor);
            if class == "player" {
                self.player = id;
            }
        }
        let first = &self.rooms[0];
        (self.phase, self.started_at, self.won_at, self.paused_for) = (Phase::Play, self.tick, None, 0);
        (self.room, self.exit, self.shut) = (0, first.exit, false);
        (self.wet, self.splashes, self.last_zap) = (false, 0, 0);
        ctx.audio.set_position(self.hum, (first.exit.0 + first.exit.1) * 0.5);
    }

    /// Puts the hero somewhere, standing still: through a door, or back to where a room begins.
    fn place_hero(&self, ctx: &mut Ctx, feet: Vec2) {
        if let Some(hero) = self.player.and_then(|id| ctx.actors.get_mut(id)) {
            (hero.pos, hero.prev, hero.vel) = (feet, feet, Vec2::ZERO);
        }
    }
}

/// The rules that play the rooms in place of a person. Not a fixed list of key presses, so
/// that a hit from an enemy or a missed jump does not end the run: walk right, jump when a
/// wall is in the way, dig when rubble is, use the sword when an enemy is close, and, in the
/// first room, climb the three steps to the ledge.
#[derive(Copy, Clone, Default)]
pub struct Bot {
    /// The tick from which the pick or the sword may swing again.
    swing_at: u64,
    /// Swings made at rubble.
    pub digs: u32,
}

impl Bot {
    /// Looks at the game and holds the keys for the next frame. Returns where the hero is,
    /// or the corner of the world when there is no hero.
    pub fn drive(&mut self, h: &mut HeadlessGame<Cave>) -> Result<Vec2, String> {
        // Where to jump from to reach the next step up: the height stood on, and the stretch of x.
        const STEPS: [(f32, f32, f32); 3] = [(144.0, 333.0, 338.5), (120.0, 374.0, 379.5), (96.0, 425.0, 430.5)];
        // There is nobody to drive at the title or at the end. The title is left with a
        // press of the jump key; at the end the keys are let go.
        let phase = h.engine.game.phase;
        if phase != Phase::Play {
            let (input, tick) = (&mut h.engine.input, h.engine.sim.time.tick);
            for key in [Key::A, Key::D, Key::J, Key::K] {
                input.set_key(key, false);
            }
            input.set_key(Key::Space, phase == Phase::Title && tick.is_multiple_of(2));
            return Ok(Vec2::ZERO);
        }
        let player = h.engine.game.player.ok_or("the room has no player")?;
        let (enemy_tag, boss_tag) = (h.engine.actors.tag("enemy"), h.engine.actors.tag("boss"));
        let tick = h.engine.time.tick;
        let hero = h.engine.actors.get(player).ok_or("the hero is gone")?;
        let (pos, on_ground, blocked, faces_left) = (hero.pos, hero.on_ground, hero.hit_wall, hero.flip);
        let centre = hero.center();
        let enemy_near = h.engine.actors.iter().any(|(_, a)| a.tags & enemy_tag != 0 && a.tags & boss_tag == 0 && (a.center() - centre).length() < 22.0);
        // The boss of the room the hero is in, while it lives.
        let room = &h.engine.game.rooms[h.engine.game.room];
        let boss = h.engine.actors.iter().find(|(_, a)| a.tags & boss_tag != 0 && a.pos.x >= room.min.x && a.pos.x < room.max.x).map(|(_, a)| a.pos);
        // Any rock that can be dug in the space just ahead of the hero, from head to foot,
        // or brambles, which the pick lights. The walls of the room are rock too, in the
        // terrain, but not rock the pick can dig.
        let rubble_ahead = h.engine.world.terrain.as_ref().is_some_and(|t| {
            let (from, to) = ((pos + Vec2::new(3.0, -12.0)).floor(), (pos + Vec2::new(11.0, -0.5)).floor());
            (from.y as i32..=to.y as i32).any(|y| (from.x as i32..=to.x as i32).any(|x| matches!(t.material_at(x, y), Some(Material::Rock | Material::Grass | Material::BurningGrass))))
        });
        // Live water ahead: wait at its edge until a zap has just gone, then wade across.
        let game = &h.engine.game;
        let since_zap = game.tick.saturating_sub(game.last_zap);
        let wait_for_zap = on_ground && game.zappers.iter().any(|z| z.room == game.room && pos.x > z.at.x - 36.0 && pos.x < z.at.x - 24.0) && since_zap > 12;

        // Which way to walk. In the first room, on the cave floor past the first step, the
        // climb was missed: go back for it. The other rooms have no climb.
        let first_room = h.engine.game.room == 0;
        let overshot = first_room && pos.y > 140.0 && pos.x > 346.0 && pos.x < 560.0;
        let (mut left, mut right) = (overshot, !overshot && !wait_for_zap);
        // A boss is fought: walk up to it from whichever side it is on, stop a little
        // short of it, turn to face it, and strike when it is in reach.
        let mut boss_in_reach = false;
        if let Some(at) = boss {
            let ahead = at.x - pos.x;
            let facing = faces_left == (ahead < 0.0);
            (left, right) = (ahead < -13.0 || (ahead < 0.0 && !facing), ahead > 13.0 || (ahead >= 0.0 && !facing));
            boss_in_reach = facing && ahead.abs() < 20.0;
        }
        // The sword for an enemy that is close; otherwise the pick for what is ahead. They
        // share the time to recover.
        let ready = tick >= self.swing_at;
        let slash = ready && (enemy_near || boss_in_reach);
        let swing = ready && !slash && rubble_ahead;
        if slash {
            self.swing_at = tick + 19;
        } else if swing {
            self.swing_at = tick + 16;
            self.digs += 1;
        }
        let at_step = first_room && STEPS.iter().any(|&(y, from, to)| (pos.y - y).abs() < 1.0 && pos.x >= from && pos.x <= to);
        let jump = on_ground && !overshot && (at_step || (blocked && !rubble_ahead));

        let input = &mut h.engine.input;
        input.set_key(Key::A, left);
        input.set_key(Key::D, right);
        input.set_key(Key::Space, jump);
        input.set_key(Key::J, swing);
        input.set_key(Key::K, slash);
        Ok(pos)
    }
}

/// Start-up configuration shared by windowed and headless runs of Lantern Deep.
pub fn game_config() -> Config {
    let mut cfg = Config::new("Lantern Deep").window_scale(4);
    cfg.gfx = GfxConfig::pixel_art();
    cfg.save_version = SAVE_VERSION.into();
    cfg
}

/// The game with no window, as the scripted run and the tests use it.
pub fn headless() -> Result<HeadlessGame<Cave>, String> {
    headless_with(Audio::silent())
}

/// The same with an `Audio` that is already connected, to hear the game from its first
/// frame: the music starts in `Cave::new`.
pub fn headless_with(audio: Audio) -> Result<HeadlessGame<Cave>, String> {
    let cfg = game_config().rewind_ticks(REWIND_TICKS);
    HeadlessGame::with_audio(&cfg, 4, audio, |ctx| Cave::new(ctx, None))
}

/// Headless Lantern Deep configured with an isolated save file path for Save/Continue tests.
pub fn headless_with_save(save_path: impl Into<PathBuf>) -> Result<HeadlessGame<Cave>, String> {
    let save_path = save_path.into();
    let cfg = game_config().rewind_ticks(REWIND_TICKS);
    HeadlessGame::with_audio(&cfg, 4, Audio::silent(), move |ctx| Cave::new(ctx, Some(save_path.clone())))
}

/// Headless Lantern Deep configured with an isolated `user_dir` for **Player Prefs** / Options tests.
pub fn headless_with_user_dir(user_dir: impl Into<PathBuf>, audio: Audio) -> Result<HeadlessGame<Cave>, String> {
    let cfg = game_config().rewind_ticks(REWIND_TICKS).user_dir(user_dir);
    HeadlessGame::with_audio(&cfg, 4, audio, |ctx| Cave::new(ctx, None))
}

/// Loads and replays a `.vlbug` bug report headlessly up to `trigger_played`, returning
/// `(played_tick, state_hash)`.
pub fn replay_bug_headless(report: &BugReport) -> Result<(u64, u64), String> {
    let mut h = headless()?;
    h.engine.enable_time_controls(HISTORY_TICKS);
    h.engine.load_bug_report(report)?;
    let max_steps = (report.input.len() as u64).saturating_mul(8).saturating_add(600);
    let mut steps = 0u64;
    while h.engine.playing_input() {
        h.step();
        steps += 1;
        if steps > max_steps {
            return Err(format!("bug report replay stalled at tick {} of {}", h.engine.time.played(), report.diagnostics.trigger_played));
        }
    }
    Ok((h.engine.time.played(), state_hash(&h)))
}

/// Leaves the title: presses the jump key for one frame and lets it go, then waits for the
/// fade to cover the picture, when play begins. Returns the hero.
pub fn start(h: &mut HeadlessGame<Cave>) -> Result<ActorId, String> {
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    for _ in 0..=FADE_TICKS {
        if let Some(hero) = h.engine.game.player {
            return Ok(hero);
        }
        h.step();
    }
    Err("the press did not leave the title".to_string())
}

/// One number for the whole state of the game: the engine's part and the game's own.
pub fn state_hash(h: &HeadlessGame<Cave>) -> u64 {
    let game = &h.engine.game;
    let mut hash = StateHash::new();
    let lit = game.fuses.iter().fold(0u64, |bits, fuse| bits * 2 + fuse.lit as u64);
    hash.write_pod(&[h.engine.state_hash(), game.won_at.unwrap_or(u64::MAX), game.enemies as u64, game.tick, game.splashes as u64 * 2 + game.wet as u64, game.room as u64, lit, game.last_zap]);
    hash.write_pod(&[game.phase as u64, game.started_at, game.paused_for]);
    hash.write_pod(&[match game.pending {
        None => 0u64,
        Some(Pending::Begin { again }) => 1 + again as u64,
        Some(Pending::Door) => 3,
        Some(Pending::Title) => 4,
    }]);
    hash.write_pod(&[game.pause.map_or(u64::MAX, |m| game.pause_menu.focus() as u64 * 1_000_000 + m.opened), game.pause.and_then(|m| m.closing).unwrap_or(u64::MAX), game.health.to_bits() as u64]);
    hash.write_pod(&[game.cam.center(), game.cam.prev()]);
    hash.finish()
}

/// Presses a key for one tick and lets it go, with every key the bot holds let go first.
fn press(h: &mut HeadlessGame<Cave>, key: Key) {
    for held in [Key::A, Key::D, Key::J, Key::K, Key::Space] {
        h.engine.input.set_key(held, false);
    }
    h.engine.input.set_key(key, true);
    h.step();
    h.engine.input.set_key(key, false);
}

/// The scripted run's pause screen. The first time (`which` 0) it opens, holds the world
/// still with its sound paused, and resumes; the second time "back to the title" is chosen.
/// Saves a picture of the pause screen each time.
fn pause_and_choose(h: &mut HeadlessGame<Cave>, dir: &str, which: u32) -> Result<(), String> {
    let hero = |h: &HeadlessGame<Cave>| h.engine.game.player.and_then(|p| h.engine.actors.get(p)).map(|a| a.pos);
    press(h, Key::Escape);
    for _ in 0..PAUSE_TICKS + 4 {
        h.step();
    }
    let game = &h.engine.game;
    if game.pause.is_none() || !h.engine.time.world_paused() || !h.engine.audio.bus_paused(Bus::Music) || !h.engine.audio.bus_paused(Bus::Effects) {
        return Err("Escape did not open the pause screen, hold the world and pause its sound".into());
    }
    let held = hero(h);
    let clock = h.engine.game.played(h.engine.time.tick);
    for _ in 0..30 {
        h.step();
    }
    if hero(h) != held {
        return Err(format!("the hero moved from {held:?} to {:?} while the game was paused", hero(h)));
    }
    if h.engine.game.played(h.engine.time.tick) != clock {
        return Err("the time of play went on while the game was paused".into());
    }
    h.render();
    h.save_output(format!("{dir}/game_{}.png", if which == 0 { "14_paused" } else { "15_paused_back_to_the_title" }))?;
    if which == 0 {
        // Resume: the picture brightens, then the world goes on with its sound.
        press(h, Key::Enter);
        for _ in 0..PAUSE_TICKS + 2 {
            h.step();
        }
        if h.engine.game.pause.is_some() || h.engine.time.world_paused() || h.engine.audio.bus_paused(Bus::Music) {
            return Err("Resume did not close the pause screen".into());
        }
        println!("game: paused for {} ticks in the first room and resumed with the hero where it was", PAUSE_TICKS * 2 + 36);
        return Ok(());
    }
    // Back to the title: down three times (past Save and Options), then confirm; a fade covers
    // the picture, and the title shows the world made again.
    press(h, Key::Down);
    press(h, Key::Down);
    press(h, Key::Down);
    h.render();
    h.save_output(format!("{dir}/game_15_paused_back_to_the_title.png"))?;
    press(h, Key::Enter);
    for _ in 0..FADE_TICKS * 2 + 4 {
        if h.engine.game.phase == Phase::Title {
            break;
        }
        h.step();
    }
    let game = &h.engine.game;
    if game.phase != Phase::Title || game.pause.is_some() || h.engine.time.world_paused() || h.engine.actors.iter().next().is_some() {
        return Err("\"back to the title\" did not go back to an empty title".into());
    }
    for _ in 0..FADE_TICKS + 2 {
        h.step();
    }
    h.render();
    h.save_output(format!("{dir}/game_16_back_at_the_title.png"))?;
    println!("game: paused in the second room and went back to the title, with the world made again");
    Ok(())
}

/// Plays a saved input log in a fresh game with no window and nobody at the keys, to the
/// end of the log. Returns the tick the exit was reached at, if it was, and the state hash.
pub fn replay_headless(log: InputLog) -> Result<(Option<u64>, u64), String> {
    let mut h = headless()?;
    if log.start_tick() != h.engine.time.played() {
        return Err(format!("the log starts at tick {}, not at the start of the game", log.start_tick()));
    }
    h.engine.play_input(log);
    while h.engine.playing_input() {
        h.step();
        if !h.engine.game.last_error.is_empty() {
            return Err(format!("script error: {}", h.engine.game.last_error));
        }
    }
    Ok((h.engine.game.won_at, state_hash(&h)))
}

/// Plays the game with no window, from the title through the rooms to the end screen, and
/// saves screenshots along the way, and the input of every tick as `game_input.rein`.
pub fn run_headless(dir: &str) -> Result<(), String> {
    let mut h = headless()?;
    h.engine.renderer.settings.gpu_timings = true;
    h.engine.record_input(PLAY_TICKS as usize);
    // Pictures: taken the first time the hero is past each mark, which is a room and how
    // far into it, and when the last room is won.
    let marks = [
        (0, 40.0, "01_start"),
        (0, 122.0, "02_in_the_pool"),
        (0, 268.0, "03_at_the_rubble"),
        (0, 320.0, "04_through_the_wall"),
        (0, 470.0, "05_on_the_ledge"),
        (0, 520.0, "06_last_rubble"),
        (1, 30.0, "07_the_second_room"),
        (1, 150.0, "08_on_the_bridge"),
        (1, 200.0, "09_the_bridge_burns"),
        (1, 232.0, "09b_at_the_brambles"),
        (1, 250.0, "09c_through_the_burnt_brambles"),
        (1, 282.0, "09d_in_the_live_water"),
        (1, 312.0, "10_at_the_crystals"),
        (2, 30.0, "10b_the_hillside"),
        (2, 270.0, "10c_over_the_first_hill"),
        (2, 340.0, "10d_by_the_pond"),
        (2, 570.0, "10e_over_the_second_hill"),
        (2, 680.0, "10f_under_the_roof"),
        (3, 30.0, "11_the_warden"),
        (3, 0.0, "12_the_warden_is_broken"),
    ];
    let (mut next_mark, mut bot) = (0, Bot::default());
    // Enemies set alight, by the hero's torch or by fire round them, and whether the picture
    // of one burning is taken yet.
    let (mut lit, mut fire_shot) = (0u32, false);
    // The hillside's day: the times of day seen there, earliest and latest.
    let mut day_seen: Option<(f32, f32)> = None;
    // The pause screen, twice: in the first room it is opened and the game resumed; in the
    // second, "back to the title" is chosen, and the game is played again from its title.
    let mut paused_times = 0;
    for frame in 0..PLAY_TICKS as u32 {
        if h.engine.game.phase == Phase::Play && h.engine.game.pending.is_none() && !h.engine.fx.transition_running() {
            let game = &h.engine.game;
            let x = game.player.and_then(|p| h.engine.actors.get(p)).map_or(0.0, |a| a.pos.x - game.rooms[game.room].min.x);
            if (paused_times == 0 && game.room == 0 && x >= 200.0) || (paused_times == 1 && game.room == 1 && x >= 100.0) {
                pause_and_choose(&mut h, dir, paused_times)?;
                paused_times += 1;
            }
        }
        let pos = bot.drive(&mut h)?;
        // The first picture is the title, before the press that leaves it is seen.
        if frame == 0 {
            h.render();
            h.save_output(format!("{dir}/game_00_title.png"))?;
        }
        h.step();

        let enemy = h.engine.actors.tag("enemy");
        lit += h.engine.actors.sensed().iter().filter(|e| e.what == Sensed::Ignited && h.engine.actors.get(e.actor).is_some_and(|a| a.tags & enemy != 0)).count() as u32;
        if !fire_shot && h.engine.actors.burning().any(|(_, a)| a.tags & enemy != 0 && a.burn.ticks == 30) {
            h.save_output(format!("{dir}/game_09e_an_enemy_on_fire.png"))?;
            fire_shot = true;
        }
        let game = &h.engine.game;
        if !game.last_error.is_empty() {
            return Err(format!("script error: {}", game.last_error));
        }
        // The second picture is taken when the hero is in the water of the pit, and the
        // twelfth when the warden is gone.
        let reached = |mark: &(usize, f32, &str)| {
            let past = game.room > mark.0 || (game.room == mark.0 && pos.x - game.rooms[mark.0].min.x >= mark.1);
            match mark.2 {
                "02_in_the_pool" => game.wet || game.room > 0,
                "12_the_warden_is_broken" => past && !game.shut,
                _ => past,
            }
        };
        if next_mark < marks.len() && reached(&marks[next_mark]) {
            h.save_output(format!("{dir}/game_{}.png", marks[next_mark].2))?;
            next_mark += 1;
        }
        if game.room == HILLSIDE
            && let Some(t) = h.engine.weather.time_of_day()
        {
            day_seen = Some(day_seen.map_or((t, t), |(a, b)| (a.min(t), b.max(t))));
        }
        if let Some(won) = h.engine.game.won_at {
            // A little later, when the end screen says how to play again.
            for _ in 0..AGAIN_AFTER + 10 {
                bot.drive(&mut h)?;
                h.step();
            }
            h.save_output(format!("{dir}/game_13_the_way_out.png"))?;
            if paused_times < 2 {
                return Err(format!("the run reached the end having paused {paused_times} times, not 2"));
            }
            let Some((first, last)) = day_seen else {
                return Err("no day clock ran on the hillside".into());
            };
            println!("game: on the hillside the time of day went from {first:.2} to {last:.2} (0.25 sunrise, 0.5 noon, 0.75 sunset)");
            if !fire_shot {
                return Err(format!("no enemy burned for half a second in the run ({lit} set alight)"));
            }
            println!("game: from the title to the exit in {won} ticks ({frame} frames), {} swings at rubble, {} enemies left, in the water {} times, paused twice and back to the title once, {lit} enemies set alight", bot.digs, h.engine.game.enemies, h.engine.game.splashes);
            let log = h.engine.stop_recording().ok_or("the input was not recorded")?;
            log.save(format!("{dir}/game_input.rein"))?;
            println!("input: {} ticks saved to {dir}/game_input.rein; state hash {:016x}", log.len(), state_hash(&h));
            h.engine.renderer.flush_gpu_times();
            println!("adapter: {}", h.engine.renderer.gpu.info.name);
            print!("{}", h.engine.renderer.gpu_times);
            return Ok(());
        }
    }
    let at = h.engine.game.player.and_then(|p| h.engine.actors.get(p)).map(|a| a.pos).unwrap_or(Vec2::ZERO);
    Err(format!("the hero did not reach the exit in {} seconds; it is at ({:.0}, {:.0}) in room {}", PLAY_TICKS / 60, at.x, at.y, h.engine.game.room))
}

/// Time held going back in the first room: the bot plays until the hero is
/// through the wall of rubble, then the rewind is held for two seconds, four seconds of
/// play at two ticks a frame, and let go. Saves pictures before, half way, at the end of it
/// and a little after, and checks that each moment shown puts the hero where it was at that
/// tick. Returns the tick the rewind began at and the tick it was let go at.
pub fn hold_rewind(dir: &str) -> Result<(u64, u64), String> {
    let mut h = headless()?;
    let mut bot = Bot::default();
    // Where the hero was at the start of each tick.
    let mut was_at = std::collections::HashMap::new();
    loop {
        let game = &h.engine.game;
        let hero = game.player.and_then(|p| h.engine.actors.get(p)).map(|a| a.pos);
        if let Some(pos) = hero {
            was_at.insert(h.engine.time.tick, pos);
            if game.room == 0 && pos.x - game.rooms[0].min.x >= 330.0 {
                break;
            }
        }
        if h.engine.time.tick > 3000 {
            return Err("the hero never got through the wall of the first room".into());
        }
        bot.drive(&mut h)?;
        h.step();
    }
    for key in [Key::A, Key::D, Key::Space, Key::Up, Key::J, Key::K] {
        h.engine.input.set_key(key, false);
    }
    h.save_output(format!("{dir}/rewind_00_before.png"))?;
    let began = h.engine.time.tick;
    h.engine.input.set_key(Key::R, true);
    // The press asks in its tick, and time goes back from the next.
    h.step();
    let frames = 120;
    for frame in 1..=frames {
        h.step();
        if !h.engine.time.is_rewinding() {
            return Err(format!("time stopped going back after {frame} frames"));
        }
        let tick = h.engine.time.tick;
        let hero = h.engine.game.player.and_then(|p| h.engine.actors.get(p)).map(|a| a.pos);
        if hero != was_at.get(&tick).copied() {
            return Err(format!("at tick {tick} the hero is at {hero:?}, not where it was then, {:?}", was_at.get(&tick)));
        }
        if frame == frames / 2 {
            h.save_output(format!("{dir}/rewind_01_half_way.png"))?;
        }
    }
    h.save_output(format!("{dir}/rewind_02_at_the_end.png"))?;
    let let_go = h.engine.time.tick;
    h.engine.input.set_key(Key::R, false);
    for _ in 0..30 {
        h.step();
    }
    if h.engine.time.is_rewinding() || h.engine.time.tick != let_go + 30 {
        return Err(format!("play did not go on from tick {let_go}: it is at {}", h.engine.time.tick));
    }
    h.save_output(format!("{dir}/rewind_03_playing_on.png"))?;
    Ok((began, let_go))
}

/// Footprints on the hillside: the bot plays to the hillside, snow is laid
/// four pixels deep over the ground ahead of the hero in a cold spell, and the hero presses
/// it two pixels deep as the bot walks on; then R is held and the trail goes back into the snow. Saves a
/// picture of each and returns how many columns of the trail were pressed, and how many
/// are still pressed after the rewind.
pub fn footprints_on_the_hillside(dir: &str) -> Result<(usize, usize), String> {
    let mut h = headless()?;
    let mut bot = Bot::default();
    let hero = loop {
        let game = &h.engine.game;
        if let Some((id, a)) = game.player.and_then(|p| Some((p, h.engine.actors.get(p)?)))
            && game.room == HILLSIDE
            && a.on_ground
            && a.pos.x - game.rooms[HILLSIDE].min.x >= 40.0
        {
            break id;
        }
        if h.engine.time.tick > 9000 {
            return Err("the hero never got to the hillside".into());
        }
        bot.drive(&mut h)?;
        h.step();
    };
    let from = h.engine.actors.get(hero).map_or(0, |a| a.pos.x as i32 - 24);
    let span = from..from + 200;
    let terrain = h.engine.world.terrain.as_mut().ok_or("no terrain")?;
    let snow = terrain.material_def(Material::Snow).colour;
    let top = |t: &Terrain, x: i32| (0..t.size().1 as i32).find(|&y| t.pixel(x, y).is_some_and(|p| p[3] > 0));
    for x in span.clone() {
        if let Some(y) = top(terrain, x).filter(|&y| terrain.solid_at(x, y)) {
            for y in (y - 4).max(0)..y {
                terrain.remake_pixel(x as u32, y as u32, Some(([snow[0], snow[1], snow[2], 255], Material::Snow)));
            }
        }
    }
    h.engine.actors.set_press(hero, 2);
    // A cold spell with a light snowfall, so the snow lies and the rain does not melt it.
    h.engine.weather.set(voidlith::sim::weather::Readings { cover: 0.8, rain: 0.15, wind: Vec2::ZERO, gust: 0.0, storm: 0.0, wetness: 0.0, cold: 0.8 });
    let tops = |h: &HeadlessGame<Cave>| {
        let t = h.engine.world.terrain.as_ref().unwrap();
        span.clone().map(|x| top(t, x)).collect::<Vec<_>>()
    };
    // The snow's surface at the start of each tick from here on.
    let laid_at = h.engine.time.tick;
    let mut was = std::collections::HashMap::from([(laid_at, tops(&h))]);
    for walked in 0..140 {
        bot.drive(&mut h)?;
        h.step();
        was.insert(h.engine.time.tick, tops(&h));
        if walked == 0 {
            h.save_output(format!("{dir}/hillside_00_fresh_snow.png"))?;
        }
    }
    for key in [Key::A, Key::D, Key::Space, Key::Up, Key::J, Key::K] {
        h.engine.input.set_key(key, false);
    }
    h.save_output(format!("{dir}/hillside_01_the_trail.png"))?;
    let laid = &was[&laid_at];
    let pressed = |now: &[Option<i32>]| now.iter().zip(laid).filter(|(n, l)| n > l).count();
    let trail = pressed(&tops(&h));
    // Two ticks back a frame: most of the way to where the snow was laid, not past it.
    h.engine.input.set_key(Key::R, true);
    for _ in 0..50 {
        h.step();
    }
    h.engine.input.set_key(Key::R, false);
    let tick = h.engine.time.tick;
    if was.get(&tick) != Some(&tops(&h)) {
        return Err(format!("after the rewind to tick {tick} the snow is not as it was then"));
    }
    h.save_output(format!("{dir}/hillside_02_rewound.png"))?;
    Ok((trail, pressed(&tops(&h))))
}

/// The cost of a tick in the second room with the hero standing still: the bot plays to
/// that room, past its puzzle to the crystals, then lets go of the keys; the burnt bridge,
/// the live water zapped every two seconds and the lit lamps go on. Times 1,200 ticks with
/// no drawing. Returns the mean and the worst, in microseconds, and how many chunks of heat,
/// moisture and charge the terrain holds then.
pub fn idle_in_the_second_room() -> Result<(f64, f64, usize), String> {
    let mut h = headless()?;
    let mut bot = Bot::default();
    while h.engine.game.room < 1 || h.engine.game.player.and_then(|p| h.engine.actors.get(p)).is_none_or(|a| a.pos.x < h.engine.game.rooms[1].min.x + 312.0) {
        if h.engine.time.tick > 4000 {
            return Err("the hero never got to the crystals of the second room".into());
        }
        bot.drive(&mut h)?;
        h.step();
    }
    for key in [Key::A, Key::D, Key::Space, Key::J] {
        h.engine.input.set_key(key, false);
    }
    for _ in 0..120 {
        h.engine.tick();
    }
    let mut spent = Vec::with_capacity(1200);
    for _ in 0..1200 {
        let t0 = std::time::Instant::now();
        h.engine.tick();
        spent.push(t0.elapsed().as_secs_f64() * 1e6);
    }
    let mean = spent.iter().sum::<f64>() / spent.len() as f64;
    let chunks = h.engine.world.terrain.as_ref().map_or(0, |t| t.fields.regions_in_use());
    Ok((mean, spent.iter().cloned().fold(0.0, f64::max), chunks))
}

/// Measures World Save CPU/GPU costs, per-room compressed `.vlsave` disk sizes,
/// `load_game` / `peek_header` times, async GPU staging overhead, and O(1) fast clip build
/// times at 30 seconds (1,800 ticks) vs 10 minutes (36,000 ticks) into a session.
pub fn bench_save() -> Result<(), String> {
    use std::time::Instant;

    fn median(vals: &mut [f64]) -> f64 {
        vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        vals[vals.len() / 2]
    }

    let tmp_dir = std::env::temp_dir().join(format!("voidlith-bench-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).map_err(|e| format!("{}: {e}", tmp_dir.display()))?;

    // 1. Walk the bot through all 4 rooms and measure save_world_cpu, save_world, async GPU
    //    staging begin/poll, compressed .vlsave size, peek_header, and load_game in each room.
    let room_targets: [(usize, f32, &str); 4] = [
        (0, 260.0, "room1"),
        (1, 210.0, "room2"),
        (2, 260.0, "hillside"),
        (3, 80.0, "room3"),
    ];
    let mut h = headless()?;
    println!("adapter: {}", h.engine.renderer.gpu.info.name);
    let mut bot = Bot::default();
    let mut next_room = 0usize;
    let mut tick_limit = 0u64;
    while next_room < room_targets.len() {
        let (target_room, target_x, label) = room_targets[next_room];
        let reached = h.engine.game.phase == Phase::Play
            && h.engine.game.pending.is_none()
            && !h.engine.fx.transition_running()
            && h.engine.game.room == target_room
            && h.engine.game.player.and_then(|p| h.engine.actors.get(p)).is_some_and(|a| a.pos.x - h.engine.game.rooms[target_room].min.x >= target_x);
        if reached {
            // Warm up CPU + GPU save once.
            let _ = h.engine.save_world_cpu()?;
            let _ = h.engine.save_world()?;

            let mut cpu_ms = [0.0f64; 5];
            let mut cpu_bytes = 0usize;
            for slot in &mut cpu_ms {
                let t0 = Instant::now();
                let s = h.engine.save_world_cpu()?;
                *slot = t0.elapsed().as_secs_f64() * 1000.0;
                cpu_bytes = s.approx_bytes();
            }

            let mut full_ms = [0.0f64; 5];
            let mut full_bytes = 0usize;
            let mut gpu_bytes = 0usize;
            let mut full_save = None;
            for slot in &mut full_ms {
                let t0 = Instant::now();
                let s = h.engine.save_world()?;
                *slot = t0.elapsed().as_secs_f64() * 1000.0;
                full_bytes = s.approx_bytes();
                gpu_bytes = s.gpu.as_ref().map_or(0, |g| g.approx_bytes());
                full_save = Some(s);
            }
            let full_save = full_save.unwrap();

            // Non-blocking async GPU staging begin + poll overhead.
            let mut async_begin_ms = [0.0f64; 5];
            let mut async_poll_ms = [0.0f64; 5];
            let mut async_frames = [0u32; 5];
            for i in 0..5 {
                let t0 = Instant::now();
                let token = h.engine.renderer.begin_gpu_save().ok_or("begin_gpu_save returned None")?;
                async_begin_ms[i] = t0.elapsed().as_secs_f64() * 1000.0;
                let mut polls = 0u32;
                let mut poll_total = 0.0f64;
                loop {
                    let tp = Instant::now();
                    let done = h.engine.renderer.poll_gpu_save();
                    poll_total += tp.elapsed().as_secs_f64() * 1000.0;
                    polls += 1;
                    if let Some((tok, _)) = done {
                        if tok != token {
                            return Err("mismatched async token".into());
                        }
                        break;
                    }
                    h.render();
                    if polls > 30 {
                        return Err("async gpu save did not finish within 30 renders".into());
                    }
                }
                async_poll_ms[i] = poll_total;
                async_frames[i] = polls;
            }

            // Disk .vlsave write, size, peek_header, and fresh-engine load_game.
            let path = tmp_dir.join(format!("{label}.vlsave"));
            let mut write_ms = [0.0f64; 5];
            for slot in &mut write_ms {
                let t0 = Instant::now();
                full_save.write_file(&path)?;
                *slot = t0.elapsed().as_secs_f64() * 1000.0;
            }
            let disk_bytes = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?.len();

            let mut peek_us = [0.0f64; 5];
            for slot in &mut peek_us {
                let t0 = Instant::now();
                let hdr = voidlith::save::peek_header(&path)?;
                *slot = t0.elapsed().as_secs_f64() * 1e6;
                if hdr.tick != full_save.tick() {
                    return Err("peek_header tick mismatch".into());
                }
            }

            let expected_hash = state_hash(&h);
            let mut load_ms = [0.0f64; 5];
            let mut fresh = headless()?;
            for slot in &mut load_ms {
                let t0 = Instant::now();
                fresh.engine.load_game(&path)?;
                *slot = t0.elapsed().as_secs_f64() * 1000.0;
                if state_hash(&fresh) != expected_hash {
                    return Err(format!("{label}: state_hash mismatch after load_game"));
                }
            }

            println!(
                "room {label} (tick {}, played {}): cpu_save {:.3} ms ({:.1} KiB) | full_save {:.3} ms ({:.1} KiB, gpu {:.1} KiB) | async begin {:.3} ms, poll {:.3} ms ({} polls) | write {:.2} ms, disk {} B ({:.1} KiB) | peek {:.1} us | load_game {:.2} ms",
                full_save.tick(),
                full_save.played(),
                median(&mut cpu_ms),
                cpu_bytes as f64 / 1024.0,
                median(&mut full_ms),
                full_bytes as f64 / 1024.0,
                gpu_bytes as f64 / 1024.0,
                median(&mut async_begin_ms),
                median(&mut async_poll_ms),
                async_frames[2],
                median(&mut write_ms),
                disk_bytes,
                disk_bytes as f64 / 1024.0,
                median(&mut peek_us),
                median(&mut load_ms),
            );
            next_room += 1;
            continue;
        }
        bot.drive(&mut h)?;
        h.step();
        tick_limit += 1;
        if tick_limit > PLAY_TICKS {
            return Err(format!("bench_save did not reach room {target_room} within {PLAY_TICKS} ticks"));
        }
    }

    // 2. Fast clips benchmark: 30 s (1,800 ticks) vs 10 min (36,000 ticks) with keep_clips(5).
    let mut ch = headless()?;
    ch.engine.keep_clips(5);
    ch.engine.clips.dir = tmp_dir.join("clips");
    start(&mut ch)?;

    let drive_patrol = |h: &mut HeadlessGame<Cave>, t: u64| {
        let phase = (t / 90) % 2;
        h.engine.input.set_key(Key::D, phase == 0);
        h.engine.input.set_key(Key::A, phase == 1);
        h.engine.input.set_key(Key::Space, t % 45 == 0);
        h.engine.input.set_key(Key::J, t % 30 == 0);
    };

    let mut normal_ms = Vec::with_capacity(36_000);
    let mut cp_frame_ms = Vec::with_capacity(300);
    let mut prev_pending = false;

    for target_played in [1_800u64, 36_000u64] {
        while ch.engine.time.played() < target_played {
            let t = ch.engine.time.played();
            drive_patrol(&mut ch, t);
            let t0 = Instant::now();
            ch.step();
            let dt = t0.elapsed().as_secs_f64() * 1000.0;
            let now_pending = ch.engine.renderer.has_pending_gpu_save();
            if now_pending && !prev_pending {
                cp_frame_ms.push(dt);
            } else {
                normal_ms.push(dt);
            }
            prev_pending = now_pending;
        }
        let cp_count = ch.engine.checkpoint_count();
        let log_len = ch.engine.input_log_len();
        let t0 = Instant::now();
        let folder = ch.engine.save_clip(5.0)?;
        let saved = ch.engine.wait_for_clip().ok_or("no clip result")??;
        let clip_s = t0.elapsed().as_secs_f64();
        let gif_bytes = saved.gif.as_ref().ok().and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len());
        println!(
            "clip @ {} s (played {}): draw+gif {:.3} s ({} frames, gif {:.1} KiB, used_checkpoint={}, cp_tick={:?}, checkpoints={}, input_log_len={}, folder={})",
            target_played / 60,
            ch.engine.time.played(),
            clip_s,
            saved.frames,
            gif_bytes as f64 / 1024.0,
            ch.engine.last_clip_used_checkpoint(),
            ch.engine.last_clip_checkpoint_tick(),
            cp_count,
            log_len,
            folder.display()
        );
    }

    let normal_mean = normal_ms.iter().sum::<f64>() / normal_ms.len().max(1) as f64;
    let cp_mean = cp_frame_ms.iter().sum::<f64>() / cp_frame_ms.len().max(1) as f64;
    let cp_max = cp_frame_ms.iter().cloned().fold(0.0, f64::max);
    let normal_p50 = median(&mut normal_ms);
    println!(
        "live frame time over 36,000 ticks (keep_clips(5)): normal mean {normal_mean:.3} ms (p50 {normal_p50:.3} ms), async-checkpoint trigger frames (n={}) mean {cp_mean:.3} ms, max {cp_max:.3} ms",
        cp_frame_ms.len()
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
    Ok(())
}

#[allow(dead_code)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg_after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1).map(String::as_str));
    let save_path = PathBuf::from(arg_after("--save").unwrap_or("save.vlsave"));
    let result = if args.iter().any(|a| a == "--bench-save") {
        bench_save()
    } else if let Some(file) = arg_after("--bug") {
        BugReport::load(file).and_then(|report| {
            let d = &report.diagnostics;
            println!(
                "bug report: engine {} game '{}' ({}/{} on {}), checkpoint played {} -> trigger played {} (errors: asset {}, script {}, tuning {}, shader {})",
                d.engine_version,
                d.game_version,
                d.os,
                d.arch,
                d.adapter_name,
                d.checkpoint_played,
                d.trigger_played,
                d.asset_errors.len(),
                d.script_errors.len(),
                d.tuning_errors.len(),
                d.shader_errors.len()
            );
            if args.iter().any(|a| a == "--headless") {
                replay_bug_headless(&report).map(|(played, hash)| {
                    println!("bug replay: reached played tick {played}; state hash {hash:016x}");
                })
            } else {
                let cfg = game_config()
                    .time_controls(HISTORY_TICKS)
                    .rewind_ticks(REWIND_TICKS)
                    .bug_report(report);
                voidlith::run(cfg, move |ctx| Cave::new(ctx, Some(save_path.clone())))
            }
        })
    } else if let Some(dir) = args.iter().position(|a| a == "--headless").map(|i| args.get(i + 1).map_or(".", String::as_str)) {
        run_headless(dir)
    } else if args.iter().any(|a| a == "--idle") {
        idle_in_the_second_room().map(|(mean, worst, chunks)| println!("an idle tick in the second room: {mean:.1} us on average, {worst:.1} us at worst, with {chunks} chunks of heat in use"))
    } else if let Some(file) = arg_after("--replay") {
        InputLog::load(file).and_then(replay_headless).map(|(won, hash)| match won {
            Some(tick) => println!("replay: reached the exit after {tick} ticks; state hash {hash:016x}"),
            None => println!("replay: the log ended before the exit; state hash {hash:016x}"),
        })
    } else {
        // Ten seconds of history to scrub through, ten the player can turn back, clips and bug reports.
        let cfg = game_config()
            .time_controls(HISTORY_TICKS)
            .rewind_ticks(REWIND_TICKS)
            .clips(CLIP_SECONDS)
            .bugs(BUG_SECONDS);
        voidlith::run(cfg, move |ctx| Cave::new(ctx, Some(save_path.clone())))
    };
    if let Err(e) = result {
        eprintln!("game failed: {e}");
        std::process::exit(1);
    }
}
