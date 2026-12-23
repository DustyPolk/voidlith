//! Whether the window fills the screen, and whether it waits for the screen's refresh (SPEC 3.1).

use crate::input::Key;
pub use voidlith_sim::prefs::WindowMode;

/// A key the engine acts on itself, with an optional key held down with it. The press of `key`
/// is not passed on to the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyChord {
    pub with: Option<Key>,
    pub key: Key,
}

/// How long a mode request may go unanswered before what the window shows counts as its
/// answer (SPEC 3.1).
const ANSWER_WITHIN_SECONDS: f64 = 2.0;

#[derive(Clone, Copy, Debug)]
enum Handover {
    Sent { mode: WindowMode, last_report: Option<WindowMode>, waited_seconds: f64 },
    Settled(WindowMode),
}

/// The window's mode and vsync. The game and the player ask for changes; the window loop
/// applies them and says what the window became.
#[derive(Clone, Copy, Debug)]
pub struct WindowState {
    asked: WindowMode,
    handover: Handover,
    vsync: bool,
}

impl WindowState {
    pub(crate) fn new(mode: WindowMode, vsync: bool) -> WindowState {
        WindowState { asked: mode, handover: Handover::Sent { mode, last_report: None, waited_seconds: 0.0 }, vsync }
    }

    /// Whether the window has yet to show the last mode handed to it. The window loop reads
    /// the mode back every frame while it has.
    #[doc(hidden)]
    pub fn in_flight(&self) -> bool {
        matches!(self.handover, Handover::Sent { .. })
    }

    /// The mode last asked for, by the game, the fullscreen key or the window itself.
    pub fn mode(&self) -> WindowMode {
        self.asked
    }

    pub fn set_mode(&mut self, mode: WindowMode) {
        self.asked = mode;
    }

    pub fn toggle_fullscreen(&mut self) {
        self.asked = self.asked.other();
    }

    /// Whether frames wait for the screen's refresh. A browser always does; there this value
    /// is kept and has no effect.
    pub fn vsync(&self) -> bool {
        self.vsync
    }

    pub fn set_vsync(&mut self, on: bool) {
        self.vsync = on;
    }

    /// Hands over the mode asked for, one change at a time: it waits while the last one is in
    /// flight. A browser rejects `exitFullscreen` while a fullscreen request is still pending,
    /// and winit drops a fullscreen request while the page still reads fullscreen.
    #[doc(hidden)]
    pub fn take_ask(&mut self) -> Option<WindowMode> {
        let Handover::Settled(shown) = self.handover else { return None };
        (self.asked != shown).then(|| {
            self.handover = Handover::Sent { mode: self.asked, last_report: None, waited_seconds: 0.0 };
            self.asked
        })
    }

    /// Takes what the window reports. While nothing is held, a change the window made by itself,
    /// such as a compositor's own fullscreen key, becomes the mode asked for.
    #[doc(hidden)]
    pub fn report_shown(&mut self, mode: WindowMode) {
        match &mut self.handover {
            Handover::Sent { mode: sent, .. } if *sent == mode => self.handover = Handover::Settled(mode),
            Handover::Sent { last_report, .. } => *last_report = Some(mode),
            Handover::Settled(shown) => {
                if self.asked == *shown {
                    self.asked = mode;
                }
                *shown = mode;
            }
        }
    }

    pub(crate) fn age_request(&mut self, dt: f64) {
        let Handover::Sent { mode, last_report, waited_seconds } = &mut self.handover else { return };
        *waited_seconds += dt;
        if *waited_seconds >= ANSWER_WITHIN_SECONDS {
            let (sent, shown) = (*mode, last_report.unwrap_or(*mode));
            if self.asked == sent {
                self.asked = shown;
            }
            self.handover = Handover::Settled(shown);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_for_the_present_mode_asks_nothing() {
        let mut w = WindowState::new(WindowMode::Windowed, true);
        w.report_shown(WindowMode::Windowed);
        w.set_mode(WindowMode::Windowed);
        assert_eq!(w.take_ask(), None);
    }

    #[test]
    fn two_toggles_cancel_and_ask_nothing() {
        let mut w = WindowState::new(WindowMode::Windowed, true);
        w.report_shown(WindowMode::Windowed);
        w.toggle_fullscreen();
        assert_eq!(w.mode(), WindowMode::Fullscreen);
        w.toggle_fullscreen();
        assert_eq!(w.take_ask(), None);
    }

    /// Wayland's compositor applies every request in order, late. A browser keeps one pending
    /// change: it drops a request that arrives while an opposite one is pending, and one for
    /// the mode it already shows or is going to.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Kind {
        InOrder,
        Browser,
        Refuses,
    }

    struct Platform {
        kind: Kind,
        shows: WindowMode,
        queue: Vec<WindowMode>,
    }

    impl Platform {
        fn request(&mut self, mode: WindowMode) {
            let pending = self.queue.last().copied();
            let dropped = match self.kind {
                Kind::InOrder => false,
                Kind::Browser => pending.unwrap_or(self.shows) == mode || pending.is_some_and(|p| p != mode),
                Kind::Refuses => true,
            };
            if !dropped {
                self.queue.push(mode);
            }
        }

        fn answer(&mut self) {
            if !self.queue.is_empty() {
                self.shows = self.queue.remove(0);
            }
        }
    }

    #[derive(Clone, Copy)]
    enum Game {
        Nothing,
        Set(WindowMode),
        Toggle,
    }

    const GAME: [Game; 4] = [Game::Nothing, Game::Set(WindowMode::Windowed), Game::Set(WindowMode::Fullscreen), Game::Toggle];
    const FRAMES: u32 = 5;
    const FRAME: f64 = 1.0 / 60.0;

    fn frame(w: &mut WindowState, c: &mut Platform, dt: f64, game: impl FnOnce(&mut WindowState)) {
        w.age_request(dt);
        game(w);
        if let Some(mode) = w.take_ask() {
            c.request(mode);
        }
    }

    struct Played {
        state: WindowState,
        platform: Platform,
        wanted: WindowMode,
    }

    fn play(kind: Kind, start: WindowMode, mut script: u32) -> Played {
        let mut w = WindowState::new(start, true);
        let opens_fullscreen = start == WindowMode::Fullscreen && kind != Kind::Refuses;
        let mut c = Platform { kind, shows: WindowMode::Windowed, queue: if opens_fullscreen { vec![start] } else { vec![] } };
        let mut wanted = start;
        for _ in 0..FRAMES {
            let (game, answers, reads) = (GAME[(script % 4) as usize], script & 4 != 0, script & 8 != 0);
            script /= 16;
            frame(&mut w, &mut c, FRAME, |w| match game {
                Game::Nothing => {}
                Game::Set(mode) => {
                    w.set_mode(mode);
                    wanted = mode;
                }
                Game::Toggle => {
                    w.toggle_fullscreen();
                    wanted = wanted.other();
                }
            });
            assert_eq!(w.mode(), wanted, "a toggle flips the last request, whatever the window read");
            if answers {
                c.answer();
            }
            if reads {
                w.report_shown(c.shows);
            }
        }
        let settle = if kind == Kind::Refuses { ANSWER_WITHIN_SECONDS } else { FRAME };
        for _ in 0..3 {
            frame(&mut w, &mut c, settle, |_| {});
            while !c.queue.is_empty() {
                c.answer();
            }
            w.report_shown(c.shows);
        }
        Played { state: w, platform: c, wanted }
    }

    #[test]
    fn every_request_reaches_the_window_through_late_and_stale_reads() {
        for kind in [Kind::InOrder, Kind::Browser] {
            for start in [WindowMode::Windowed, WindowMode::Fullscreen] {
                for script in 0..16u32.pow(FRAMES) {
                    let at = format!("{kind:?} start {start:?}, script {script:#x}");
                    let Played { state: mut w, platform: c, wanted } = play(kind, start, script);
                    assert_eq!(c.shows, wanted, "{at}: the window ends where the game last asked");
                    assert_eq!(w.mode(), wanted, "{at}");
                    w.set_mode(wanted);
                    assert_eq!(w.take_ask(), None, "{at}: a settled window is asked nothing");
                }
            }
        }
    }

    #[test]
    fn a_refused_request_settles_on_what_the_window_shows_and_is_not_asked_again() {
        for start in [WindowMode::Windowed, WindowMode::Fullscreen] {
            for script in 0..16u32.pow(FRAMES) {
                let at = format!("start {start:?}, script {script:#x}");
                let Played { state: mut w, platform: c, .. } = play(Kind::Refuses, start, script);
                assert_eq!(c.shows, WindowMode::Windowed, "{at}");
                assert_eq!(w.mode(), c.shows, "{at}: past the bound the mode is what the window shows");
                assert!(!w.in_flight(), "{at}");
                assert_eq!(w.take_ask(), None, "{at}: no request is asked again by itself");
            }
        }
    }

    #[test]
    fn a_change_the_window_makes_by_itself_becomes_the_mode() {
        let mut w = WindowState::new(WindowMode::Windowed, true);
        w.report_shown(WindowMode::Windowed);
        w.report_shown(WindowMode::Fullscreen);
        assert_eq!(w.mode(), WindowMode::Fullscreen);
        assert_eq!(w.take_ask(), None);
        w.toggle_fullscreen();
        assert_eq!(w.take_ask(), Some(WindowMode::Windowed));
    }
}
