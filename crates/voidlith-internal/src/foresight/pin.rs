//! The pin (SPEC.md section 6): the developer's half of Foresight. One control in the tuning
//! panel, and one key, pin the film the game asks for. The game then stands in the time
//! controls' pause, so no tick runs: the game does not see its button let go, nothing is
//! recorded, and the world is not changed. The film plays on, a step in each displayed
//! frame, through `Foresight::advance`, the code a held tick moves it with. A tuned value
//! that changes starts it again from a fresh copy of the frozen world.
//!
//! Whether a film is pinned is the time controls' to say (`TimeControls::pinned`,
//! `TimelineCore::is_pinned`): the pin is their pause for as long as that pause stands as it was
//! made, so going on, a step and a scrub end it by what they do.

use crate::engine::{Engine, Game};
use crate::input::Key;

/// What stands beside the tuning panel's pin control (`Engine::foresight_pin`).
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Pin {
    /// The game asks for a film, and the control pins it.
    Ready,
    /// The film is pinned, and this is what the game finds when it is unpinned.
    Pinned(Waits),
    /// The control cannot pin, and why.
    Refused(PinRefusal),
}

/// What waits for the game's first tick after an unpin. While a film is pinned no tick runs,
/// so what happened to the keys and to the window since is told to that tick, all at once.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Waits {
    /// Every key and button the game saw held is still held.
    Nothing,
    /// A key or button the game saw held was let go. The game sees it released, and a game
    /// that acts on the release acts.
    Release,
    /// The window lost focus, and the engine let go of the keys (`Input::focus_lost`). The
    /// game is told so, and can tell it from the player letting go.
    FocusLost,
}

impl Waits {
    /// What the panel says under the control, in the panel's words.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Waits::Nothing => None,
            Waits::Release => Some("a held button was let go: the unpin releases it, and the game may commit"),
            Waits::FocusLost => Some("the window lost focus: the unpin tells the game that, not a release"),
        }
    }
}

/// Why the pin control cannot pin.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PinRefusal {
    /// The time controls are off. The pin is their pause.
    TimeControlsOff,
    /// The game asks for no film now.
    NoFilm,
}

impl PinRefusal {
    /// What the panel says under the control, in the panel's words.
    pub fn why(self) -> &'static str {
        match self {
            PinRefusal::TimeControlsOff => "the time controls are off, and the pin is their pause: turn them on with Config::time_controls or Engine::enable_time_controls",
            PinRefusal::NoFilm => "no film to pin: the game asks for none now",
        }
    }
}

/// What the panel says under the control while a film is pinned, and while one can be.
pub(crate) const PINNED: &str = "pinned: the game stands still and its world is not changed. change a tuned value and the film starts again from a fresh copy";
pub(crate) const READY: &str = "the game waits and the film plays on while you change tuned values";

impl crate::engine::EngineHostRef<'_> {
    pub(crate) fn foresight_pin(&self) -> Pin {
        if self.pinned() {
            Pin::Pinned(if self.input.focus_lost_since_tick() {
                Waits::FocusLost
            } else if self.input.let_go_since_tick() {
                Waits::Release
            } else {
                Waits::Nothing
            })
        } else if !self.timeline_core.time_controls_on() {
            Pin::Refused(PinRefusal::TimeControlsOff)
        } else if !self.foresight.pinnable(self.sim, self.tuning) {
            Pin::Refused(PinRefusal::NoFilm)
        } else {
            Pin::Ready
        }
    }

    pub(crate) fn pinned(&self) -> bool {
        self.timeline_core.is_pinned(self.timeline_controls, self.sim.world.epoch())
    }
}

impl crate::engine::EngineHost<'_> {
    pub(crate) fn foresight_pin(&self) -> Pin {
        self.as_ref().foresight_pin()
    }

    pub(crate) fn pin_foresight(&mut self) -> Result<(), PinRefusal> {
        match self.foresight_pin() {
            Pin::Refused(why) => Err(why),
            Pin::Ready => {
                self.timeline_core.pin(self.timeline_controls, self.sim.world.epoch());
                Ok(())
            }
            Pin::Pinned(_) => Ok(()),
        }
    }

    pub(crate) fn unpin_foresight(&mut self) {
        if self.as_ref().pinned() {
            crate::timeline::TimelineCore::unpin(self.timeline_controls);
        }
    }

    pub(crate) fn toggle_pin(&mut self) {
        if self.as_ref().pinned() {
            self.unpin_foresight();
        } else if self.pin_foresight().is_ok() && !self.panel.open {
            self.panel.set_open(true);
        }
    }

    pub(crate) fn pin_frame(&mut self) {
        self.timeline_core.forget_ended_pin(self.timeline_controls, self.sim.world.epoch());
        if let Some(key) = self.panel.pin_key.filter(|&key| self.input.frame_pressed(key)) {
            let was = self.as_ref().pinned();
            self.toggle_pin();
            if self.as_ref().pinned() != was {
                self.input.withhold(key);
            }
        }
        if self.as_ref().pinned() {
            let wind_x = self.renderer.settings.wind.x;
            self.foresight.advance(self.sim, self.tuning, wind_x);
        }
    }
}

impl<G: Game> Engine<G> {
    /// What the tuning panel's pin control would do now, and what it says.
    pub fn foresight_pin(&self) -> Pin {
        self.host_ref().foresight_pin()
    }

    /// Pins the film the game asks for, as the tuning panel's control and its key do
    /// (SPEC 6). The game pauses as `pause` has it, so no tick runs and nothing is recorded,
    /// and the film plays on, a step in each displayed frame: it loops or stays as the
    /// game's `Playback` says, and starts again from a fresh copy of the frozen world when a
    /// tuned value changes. `unpin_foresight` ends it, and so do `resume`, `step_tick`, a
    /// scrub and a replay, before they do their own work. It needs the time controls and a
    /// film that is asked for, and says which is missing.
    pub fn pin_foresight(&mut self) -> Result<(), PinRefusal> {
        self.host_mut().pin_foresight()
    }

    /// Unpins the film and puts back the pause it was pinned in: a game that ran goes on
    /// with live input, as `resume` has it, and one the time controls had paused stays
    /// paused. The game's next tick is told what happened meanwhile (`Waits`): a button let
    /// go while the film was pinned is released in that tick. Does nothing with no film
    /// pinned.
    pub fn unpin_foresight(&mut self) {
        self.host_mut().unpin_foresight();
    }

    /// The key that pins and unpins the film: F2 by default, `None` for no key. It acts on
    /// each press since the frame before, by the time controls' rule (SPEC 18.3). A press
    /// that pins or unpins is kept from the game, which would see it in its first tick after
    /// the unpin; with no film to pin it does nothing and reaches the game.
    pub fn set_foresight_pin_key(&mut self, key: Option<Key>) {
        self.panel.pin_key = key;
    }
}
