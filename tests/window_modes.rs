use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::engine::{KeyChord, WindowMode};

#[derive(Clone, Default)]
struct Watcher {
    enter_presses: u32,
    enter_down_ticks: u32,
    ticks: u32,
    hold: bool,
    setting: Option<WindowMode>,
}

impl Game for Watcher {
    fn update(&mut self, ctx: &mut Ctx) {
        self.ticks += 1;
        self.enter_presses += ctx.input.key_pressed(Key::Enter) as u32;
        self.enter_down_ticks += ctx.input.key_down(Key::Enter) as u32;
        ctx.time.pause_world(self.hold);
        if let Some(mode) = self.setting {
            ctx.window().set_mode(mode);
        }
    }

    fn draw(&self, _: &mut Frame) {}
}

fn config() -> Config {
    let mut cfg = Config::new("window modes");
    cfg.gfx = GfxConfig::headless_test((64, 36));
    cfg
}

fn game(cfg: &Config) -> HeadlessGame<Watcher> {
    HeadlessGame::without_gpu(cfg, 1, |_| Watcher::default()).unwrap()
}

#[test]
fn alt_enter_toggles_fullscreen_and_the_game_never_sees_enter() {
    let mut g = game(&config());
    assert_eq!(g.engine.window.mode(), WindowMode::Windowed);
    g.engine.input.set_key(Key::Alt, true);
    g.tap_key(Key::Enter);
    assert_eq!(g.engine.window.mode(), WindowMode::Fullscreen);
    g.engine.input.set_key(Key::Alt, false);
    g.step_ticks(3);
    assert_eq!((g.engine.game.enter_presses, g.engine.game.enter_down_ticks), (0, 0));

    g.engine.input.set_key(Key::Alt, true);
    g.tap_key(Key::Enter);
    g.engine.input.set_key(Key::Alt, false);
    assert_eq!(g.engine.window.mode(), WindowMode::Windowed);

    g.tap_key(Key::Enter);
    assert_eq!(g.engine.game.enter_presses, 1, "Enter on its own is the game's again after the chord");
}

#[test]
fn no_fullscreen_key_leaves_enter_to_the_game() {
    let mut cfg = config();
    cfg.fullscreen_key = None;
    let mut g = game(&cfg);
    g.engine.input.set_key(Key::Alt, true);
    g.tap_key(Key::Enter);
    g.engine.input.set_key(Key::Alt, false);
    assert_eq!(g.engine.window.mode(), WindowMode::Windowed);
    assert_eq!(g.engine.game.enter_presses, 1);
}

#[test]
fn a_chord_with_no_held_key_is_one_key() {
    let mut cfg = config();
    cfg.fullscreen_key = Some(KeyChord { with: None, key: Key::F11 });
    let mut g = game(&cfg);
    g.tap_key(Key::Enter);
    assert_eq!(g.engine.window.mode(), WindowMode::Windowed);
    g.tap_key(Key::F11);
    assert_eq!(g.engine.window.mode(), WindowMode::Fullscreen);
}

#[test]
fn ctx_window_asks_for_a_mode_and_vsync_once() {
    let mut g = game(&config());
    g.engine.window.report_shown(WindowMode::Windowed);
    {
        let mut ctx = g.engine.ctx();
        ctx.window().set_mode(WindowMode::Fullscreen);
        ctx.window().set_vsync(false);
        assert_eq!(ctx.window().mode(), WindowMode::Fullscreen, "the game reads its own request back");
        assert!(!ctx.window().vsync());
    }
    assert_eq!(g.engine.window.take_ask(), Some(WindowMode::Fullscreen));
    assert_eq!(g.engine.window.take_ask(), None, "an ask is handed to the window once");
    g.engine.window.report_shown(WindowMode::Fullscreen);
    g.engine.ctx().window().set_mode(WindowMode::Fullscreen);
    assert_eq!(g.engine.window.take_ask(), None, "the mode the window has asks nothing");
}

#[test]
fn the_mode_starts_from_config() {
    let mut cfg = config();
    cfg.window = WindowMode::Fullscreen;
    cfg.vsync = false;
    let mut g = game(&cfg);
    assert_eq!(g.engine.window.mode(), WindowMode::Fullscreen);
    assert!(!g.engine.window.vsync());
    assert_eq!(g.engine.window.take_ask(), None, "the window opens in the mode, so nothing is asked");
}

#[test]
fn a_chord_while_paused_still_toggles() {
    let mut g = game(&config());
    g.engine.game.hold = true;
    g.step_ticks(2);
    g.engine.input.set_key(Key::Alt, true);
    g.tap_key(Key::Enter);
    g.engine.input.set_key(Key::Alt, false);
    assert_eq!(g.engine.window.mode(), WindowMode::Fullscreen);
    g.step_ticks(2);
    assert_eq!(g.engine.game.enter_presses, 0);
}

#[test]
fn a_saved_windowed_setting_survives_a_stale_read_back_after_a_fullscreen_start() {
    let mut cfg = config();
    cfg.window = WindowMode::Fullscreen;
    let mut g = HeadlessGame::without_gpu(&cfg, 1, |_| Watcher { setting: Some(WindowMode::Windowed), ..Watcher::default() }).unwrap();
    g.engine.window.report_shown(WindowMode::Windowed);
    g.step();
    assert_eq!(g.engine.window.mode(), WindowMode::Windowed);
    assert_eq!(g.engine.window.take_ask(), None, "the window has not shown the start mode yet, so the opposite request waits");
    g.engine.window.report_shown(WindowMode::Fullscreen);
    g.step();
    assert_eq!(g.engine.window.take_ask(), Some(WindowMode::Windowed), "the start mode arrived, so the game's request goes out");
    g.engine.window.report_shown(WindowMode::Windowed);
    g.step();
    assert_eq!(g.engine.window.take_ask(), None, "settled where the game asked");
}

#[test]
fn a_chord_split_by_a_frame_and_let_go_before_the_next_still_toggles() {
    let mut g = game(&config());
    g.engine.input.set_key(Key::Alt, true);
    g.step();
    g.engine.input.set_key(Key::Enter, true);
    g.engine.input.set_key(Key::Enter, false);
    g.engine.input.set_key(Key::Alt, false);
    g.step_ticks(3);
    assert_eq!((g.engine.window.mode(), g.engine.game.enter_presses), (WindowMode::Fullscreen, 0));
}

#[derive(Clone, Default)]
struct Presser {
    tick: u64,
    enter_presses: u32,
}

impl Game for Presser {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = self.tick;
        self.tick += 1;
        for key in [Key::Alt, Key::Enter] {
            if tick == 30 {
                ctx.input.queue_key(key, true);
            } else if tick == 33 {
                ctx.input.queue_key(key, false);
            }
        }
        self.enter_presses += ctx.input.key_pressed(Key::Enter) as u32;
    }

    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn a_chord_queued_from_update_is_hidden_from_the_game_in_a_two_tick_frame() {
    let mut g = HeadlessGame::without_gpu(&config(), 1, |_| Presser::default()).unwrap();
    g.step_ticks(30);
    g.engine.advance(2.0 / 60.0);
    assert!(g.engine.game.tick >= 32, "one frame ran the tick that queued the chord and the tick after it");
    g.step_ticks(30);
    assert_eq!((g.engine.window.mode(), g.engine.game.enter_presses), (WindowMode::Fullscreen, 0));
}

fn chord(g: &mut HeadlessGame<Watcher>) {
    g.engine.input.set_key(Key::Alt, true);
    g.tap_key(Key::Enter);
    g.engine.input.set_key(Key::Alt, false);
}

fn asks_sent_while_window_shows(g: &mut HeadlessGame<Watcher>, frames: u32, shows: WindowMode) -> Vec<WindowMode> {
    let mut sent = Vec::new();
    for _ in 0..frames {
        g.step();
        sent.extend(g.engine.window.take_ask());
        g.engine.window.report_shown(shows);
    }
    sent
}

#[test]
fn alt_enter_on_a_stale_read_after_a_fullscreen_start_leaves_fullscreen() {
    let mut cfg = config();
    cfg.window = WindowMode::Fullscreen;
    let mut g = game(&cfg);
    g.engine.window.report_shown(WindowMode::Windowed);
    chord(&mut g);
    assert_eq!(g.engine.window.mode(), WindowMode::Windowed, "the toggle flips the start mode, not a read the window has not confirmed");
    assert_eq!(g.engine.window.take_ask(), None, "the window has not shown the start mode yet, so the toggle waits");
    assert_eq!(asks_sent_while_window_shows(&mut g, 1, WindowMode::Fullscreen), vec![]);
    assert_eq!(asks_sent_while_window_shows(&mut g, 3, WindowMode::Windowed), vec![WindowMode::Windowed], "the start mode arrived, so the toggle goes out once");
    assert_eq!(g.engine.window.mode(), WindowMode::Windowed);
}

#[test]
fn two_toggles_before_the_window_answers_end_where_they_started() {
    let mut g = game(&config());
    g.engine.window.report_shown(WindowMode::Windowed);
    chord(&mut g);
    assert_eq!(g.engine.window.take_ask(), Some(WindowMode::Fullscreen));
    g.engine.window.report_shown(WindowMode::Windowed);
    chord(&mut g);
    assert_eq!(g.engine.window.mode(), WindowMode::Windowed, "the second toggle flips the first request");
    assert_eq!(g.engine.window.take_ask(), None, "and waits for the window to answer the first");
    assert_eq!(asks_sent_while_window_shows(&mut g, 1, WindowMode::Fullscreen), vec![]);
    assert_eq!(asks_sent_while_window_shows(&mut g, 3, WindowMode::Windowed), vec![WindowMode::Windowed]);
    assert_eq!(g.engine.window.mode(), WindowMode::Windowed);
}

const TWO_SECONDS_AT_60_HZ: u32 = 120;

#[test]
fn a_refused_fullscreen_counts_as_answered_with_what_the_window_shows() {
    let mut g = game(&config());
    g.engine.window.report_shown(WindowMode::Windowed);
    g.engine.ctx().window().set_mode(WindowMode::Fullscreen);
    assert_eq!(g.engine.window.take_ask(), Some(WindowMode::Fullscreen));
    assert_eq!(asks_sent_while_window_shows(&mut g, 10, WindowMode::Windowed), vec![]);
    assert_eq!(g.engine.window.mode(), WindowMode::Fullscreen, "within the bound the request still stands");
    g.engine.ctx().window().set_mode(WindowMode::Windowed);
    assert_eq!(asks_sent_while_window_shows(&mut g, TWO_SECONDS_AT_60_HZ, WindowMode::Windowed), vec![], "the window never left windowed, so the windowed request asks nothing");
    assert_eq!(g.engine.window.mode(), WindowMode::Windowed);
    assert!(!g.engine.window.in_flight());

    g.engine.ctx().window().set_mode(WindowMode::Fullscreen);
    assert_eq!(g.engine.window.take_ask(), Some(WindowMode::Fullscreen));
    assert_eq!(asks_sent_while_window_shows(&mut g, TWO_SECONDS_AT_60_HZ + 1, WindowMode::Windowed), vec![], "a refused request is not asked again");
    assert_eq!(g.engine.window.mode(), WindowMode::Windowed, "after the bound the mode is what the window shows");
    chord(&mut g);
    assert_eq!(g.engine.window.take_ask(), Some(WindowMode::Fullscreen), "a press after the bound asks again");
}

#[test]
fn a_request_held_behind_an_ignored_fullscreen_start_does_not_undo_the_player_later() {
    let mut cfg = config();
    cfg.window = WindowMode::Fullscreen;
    let mut g = game(&cfg);
    g.engine.window.report_shown(WindowMode::Windowed);
    g.engine.ctx().window().set_mode(WindowMode::Windowed);
    assert_eq!(asks_sent_while_window_shows(&mut g, 600, WindowMode::Windowed), vec![]);
    assert_eq!(asks_sent_while_window_shows(&mut g, 3, WindowMode::Fullscreen), vec![], "the player's own fullscreen key, long after the start");
    assert_eq!(g.engine.window.mode(), WindowMode::Fullscreen, "the mode follows the player");
}
