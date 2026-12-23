//! Key prompts: the first time a set piece needs a verb the player has not used yet, a line
//! naming its keys fades in at the bottom of the screen, and fades out once the verb is
//! used. It names the keyboard's keys or the pad's buttons, whichever was used last
//! (`Input::hint`), as `examples/scripted` does. Under the Autopilot nothing is shown.
//!
//! The prompts' state is plain data in the game, the same whoever plays: only what is drawn
//! depends on the Autopilot, so a replay of the Autopilot's input plays out the same.

use super::player::{VERBS, Verb};
use voidlith::prelude::*;
use voidlith::gfx::font::{Align, FontId};
use serde::{Deserialize, Serialize};

/// Ticks a prompt takes to fade in, and to fade out.
const FADE: u64 = 20;
/// Ticks a prompt stays at most, if the verb is not used.
const LONGEST: u64 = 480;

#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Prompts {
    /// Verbs used or prompted for already, as bits (`Verb::bit`): never prompted again.
    seen: u8,
    /// Verbs needed and waiting for their prompt.
    waiting: u8,
    /// The prompt on screen: its verb, the tick it began, and the tick it began to go.
    showing: Option<(Verb, u64, Option<u64>)>,
}

impl Prompts {
    /// A piece needs `verb` now.
    pub fn need(&mut self, verb: Verb) {
        if self.seen & verb.bit() == 0 {
            self.waiting |= verb.bit();
        }
    }

    /// One tick: `used` holds the verbs used in this tick, as bits.
    pub fn tick(&mut self, tick: u64, used: u8) {
        self.seen |= used;
        self.waiting &= !self.seen;
        if let Some((verb, since, gone)) = &mut self.showing {
            if gone.is_none() && (used & verb.bit() != 0 || tick >= *since + LONGEST) {
                *gone = Some(tick);
            }
            if gone.is_some_and(|at| tick >= at + FADE) {
                self.showing = None;
            }
        }
        if self.showing.is_none()
            && let Some(verb) = VERBS.into_iter().find(|v| self.waiting & v.bit() != 0)
        {
            self.waiting &= !verb.bit();
            self.seen |= verb.bit();
            self.showing = Some((verb, tick, None));
        }
    }

    /// The prompt on screen at `tick` and how opaque it is, 0 to 1. `None` under the
    /// Autopilot, and when no prompt shows.
    pub fn on_screen(&self, tick: u64, autopilot: bool) -> Option<(Verb, f32)> {
        if autopilot {
            return None;
        }
        let (verb, since, gone) = self.showing?;
        let rise = (tick.saturating_sub(since) as f32 / FADE as f32).min(1.0);
        let fall = gone.map_or(1.0, |at| 1.0 - tick.saturating_sub(at) as f32 / FADE as f32);
        let a = rise.min(fall);
        (a > 0.0).then_some((verb, a))
    }

    /// Draws the prompt on screen, if any, centred near the bottom.
    pub fn draw(&self, frame: &mut Frame, font: FontId, tick: u64, autopilot: bool) {
        let Some((verb, a)) = self.on_screen(tick, autopilot) else { return };
        let line = frame.input().hint(verb.hint());
        let w = frame.virtual_size().x;
        frame
            .ui_text_box(font, Vec2::new(0.0, 166.0), w, Align::Center, &line)
            .tint(Color::hex(0xfdf07a))
            .outline(Color::hex(0x0b0d1a))
            .opacity(a);
    }
}
