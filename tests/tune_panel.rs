#![cfg(feature = "debug-overlay")]

#[path = "../examples/showcase.rs"]
#[allow(dead_code)]
mod showcase;

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::engine::tuning::{TuneSide, TuneTab, WidgetRect};
use voidlith::gfx::Gi;
use voidlith::input::PadButton;

#[derive(Clone, Default)]
struct Watcher {
    presses: u32,
    releases: u32,
    held: u32,
    keys: u32,
    f3: u32,
}

const TYPING_KEYS: [Key; 7] = [Key::Num0, Key::Num2, Key::Num3, Key::Num5, Key::Enter, Key::Escape, Key::Backspace];

impl Watcher {
    fn init(_: &mut Ctx) -> Self {
        Watcher::default()
    }
}

impl Game for Watcher {
    fn update(&mut self, ctx: &mut Ctx) {
        let input = &ctx.input;
        self.presses += input.mouse_pressed(MouseButton::Left) as u32;
        self.releases += input.mouse_released(MouseButton::Left) as u32;
        self.held += input.mouse_down(MouseButton::Left) as u32;
        self.keys += TYPING_KEYS.iter().filter(|&&k| input.key_pressed(k)).count() as u32;
        self.f3 += input.key_pressed(Key::F3) as u32;
    }
    fn draw(&self, _: &mut Frame) {}
}

fn game() -> HeadlessGame<Watcher> {
    let mut cfg = Config::new("tune panel");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 4, Watcher::init).unwrap();
    h.engine.record_input(600);
    h.engine.set_tune_panel(true);
    h.step();
    h
}

fn rect(h: &HeadlessGame<impl Game>, key: &str) -> WidgetRect {
    h.engine.tune_widget_rect(key).unwrap_or_else(|| panic!("the panel drew no {key}"))
}

fn mouse(h: &mut HeadlessGame<impl Game>, at: Vec2, down: bool) {
    h.engine.input.mouse_window = at;
    h.engine.input.set_mouse_button(MouseButton::Left, down);
    h.step();
}

fn click(h: &mut HeadlessGame<impl Game>, at: Vec2) {
    mouse(h, at, true);
    mouse(h, at, false);
}

fn drag(h: &mut HeadlessGame<impl Game>, from: Vec2, to: Vec2) {
    mouse(h, from, true);
    mouse(h, to, true);
    mouse(h, to, false);
}

fn key(h: &mut HeadlessGame<impl Game>, k: Key, text: &str) {
    h.engine.input.set_key(k, true);
    h.engine.input.type_text(text);
    h.step();
    h.engine.input.set_key(k, false);
    h.step();
}

fn recorded_left(h: &HeadlessGame<Watcher>) -> bool {
    let log = h.engine.input_log().unwrap();
    (log.start_tick()..log.end_tick()).any(|t| log.get(t).unwrap().mouse_down(MouseButton::Left))
}

fn unfold(h: &mut HeadlessGame<impl Game>, group: &str) {
    let heading = rect(h, group);
    click(h, heading.centre());
}

#[test]
fn drag_changes_value_and_ctrl_makes_it_finer() {
    let mut h = game();
    assert!(h.engine.tune_widget_rect("debug_speed").is_none(), "folded at first");
    unfold(&mut h, "debug");
    let bar = rect(&h, "debug_speed");
    assert!(bar.min.x >= 1280.0 - 384.0 && bar.size.x > 100.0, "on the right, in units of 2 pixels: {bar:?}");
    drag(&mut h, bar.centre(), bar.centre() - Vec2::new(40.0, 0.0));
    let plain = 1.0 - h.engine.timeline.controls.speed;
    assert!((plain - 40.0 * 0.99 / bar.size.x).abs() < 1e-4, "40 pixels of a bar for 0.01 to 1 moved it by {plain}");
    h.engine.input.set_key(Key::Ctrl, true);
    let before = h.engine.timeline.controls.speed;
    drag(&mut h, bar.centre(), bar.centre() - Vec2::new(40.0, 0.0));
    let fine = before - h.engine.timeline.controls.speed;
    assert!((fine * 10.0 - plain).abs() < 1e-4, "with Ctrl a tenth of the step: {fine} against {plain}");
    let dragged = h.engine.timeline.controls.speed;
    click(&mut h, bar.centre());
    key(&mut h, Key::Enter, "");
    assert_eq!(h.engine.timeline.controls.speed, dragged, "Enter on the value as shown changes nothing");
    assert_eq!((h.engine.game.presses, h.engine.game.held), (0, 0), "the game saw none of it");
}

#[test]
fn drag_release_is_seen() {
    let mut h = game();
    unfold(&mut h, "debug");
    let bar = rect(&h, "debug_speed");
    mouse(&mut h, bar.centre(), true);
    mouse(&mut h, Vec2::new(200.0, bar.centre().y), true);
    let dragged = h.engine.timeline.controls.speed;
    assert!(dragged < 0.02, "dragged to the bottom of the range: {dragged}");
    mouse(&mut h, Vec2::new(200.0, bar.centre().y), false);
    mouse(&mut h, bar.centre() + Vec2::new(60.0, 0.0), false);
    assert_eq!(h.engine.timeline.controls.speed, dragged, "the panel saw the button let go");
    let g = &h.engine.game;
    assert_eq!((g.presses, g.releases, g.held), (0, 0, 0), "the game saw neither the press, the hold nor the release");
    assert!(!recorded_left(&h), "nor did the recording");
    h.engine.set_debug_speed(1.0);
    click(&mut h, Vec2::new(200.0, 300.0));
    assert_eq!(h.engine.game.presses, 1);
}

#[test]
fn click_over_panel_is_withheld_also_while_paused() {
    let mut h = game();
    h.engine.enable_time_controls(120);
    let view = rect(&h, "view");
    click(&mut h, view.centre());
    assert!(h.engine.tune_widget_rect("show_stats").is_some(), "the click unfolded the group");
    assert_eq!(h.engine.game.presses, 0);
    assert!(!recorded_left(&h), "a click on the panel is not recorded");
    click(&mut h, Vec2::new(10.0, 10.0));
    assert_eq!(h.engine.game.presses, 1, "a click beside the panel reaches the game");
    assert!(recorded_left(&h), "and is recorded");

    h.engine.pause();
    let (ticks, held) = (h.engine.time.tick, h.engine.game.held);
    let stats = rect(&h, "show_stats");
    for _ in 0..3 {
        click(&mut h, stats.centre());
    }
    assert!(h.engine.renderer.settings.show_stats, "three clicks while paused: on");
    h.engine.step_tick();
    h.step();
    h.step();
    assert_eq!((h.engine.time.tick, h.engine.game.presses, h.engine.game.held), (ticks + 1, 1, held), "the stepped tick saw none of them");
    let log = h.engine.input_log().unwrap();
    assert!(!log.get(ticks).unwrap().mouse_down(MouseButton::Left), "nor was one recorded");
    click(&mut h, Vec2::new(10.0, 10.0));
    h.engine.step_tick();
    h.step();
    assert_eq!(h.engine.game.presses, 2, "a click beside it while paused waits for the next tick");
}

#[test]
fn typed_number() {
    let mut h = game();
    unfold(&mut h, "debug");
    let bar = rect(&h, "debug_speed");
    click(&mut h, bar.centre());
    key(&mut h, Key::Num0, "0");
    h.engine.input.type_text(".");
    h.step();
    key(&mut h, Key::Num5, "5");
    assert_eq!(h.engine.timeline.controls.speed, 1.0, "nothing changes until Enter");
    key(&mut h, Key::Enter, "");
    assert_eq!(h.engine.timeline.controls.speed, 0.5);
    click(&mut h, bar.centre());
    key(&mut h, Key::Num2, "2");
    key(&mut h, Key::Escape, "");
    assert_eq!(h.engine.timeline.controls.speed, 0.5);
    click(&mut h, bar.centre());
    h.engine.input.type_text("0.33");
    h.step();
    key(&mut h, Key::Backspace, "");
    assert_eq!(h.engine.game.keys, 0, "no key typed into the panel reached the game");
    click(&mut h, Vec2::new(10.0, 10.0));
    assert_eq!(h.engine.timeline.controls.speed, 0.3);
    for _ in 0..4 {
        h.step();
    }
    assert_eq!(h.engine.game.presses, 1, "the click elsewhere, beside the panel, is the game's");
    click(&mut h, bar.centre());
    key(&mut h, Key::Num5, "5");
    key(&mut h, Key::Enter, "");
    assert_eq!(h.engine.timeline.controls.speed, 1.0);
}

#[test]
fn the_hotkey_opens_and_closes_it_and_reaches_the_game() {
    let mut cfg = Config::new("tune keys");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 4, Watcher::init).unwrap();
    assert!(!h.engine.tune_panel_open());
    key(&mut h, Key::F3, "");
    assert!(h.engine.tune_panel_open() && h.engine.tune_widget_rect("debug").is_some());
    assert_eq!(h.engine.game.f3, 1, "F3 reaches the game too");
    h.engine.input.set_pad_button(PadButton::Select, true);
    h.engine.input.set_pad_button(PadButton::Start, true);
    h.step();
    assert!(!h.engine.tune_panel_open(), "Select with Start closes it");
    assert!(h.engine.tune_widget_rect("debug").is_none(), "and nothing of it is left to find");
    h.engine.set_tune_keys(None);
    key(&mut h, Key::F3, "");
    assert!(!h.engine.tune_panel_open(), "no keys, no hotkey");
}

#[test]
fn pictures_over_the_showcase() {
    let dir = "target/shots/63b";
    std::fs::create_dir_all(dir).unwrap();
    let mut h = showcase::headless().unwrap();
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    for _ in 0..40 {
        h.step();
    }
    key(&mut h, Key::F3, "");
    h.engine.input.mouse_window = Vec2::new(200.0, 200.0);
    h.step();
    h.save_output(format!("{dir}/folded.png")).unwrap();
    unfold(&mut h, "view");
    unfold(&mut h, "debug");
    let view = rect(&h, "buffer_view");
    h.engine.input.mouse_window = view.centre();
    h.step();
    h.save_output(format!("{dir}/unfolded.png")).unwrap();
    let bar = rect(&h, "debug_speed");
    mouse(&mut h, bar.centre() + Vec2::new(40.0, 0.0), true);
    mouse(&mut h, bar.centre() - Vec2::new(20.0, 0.0), true);
    h.save_output(format!("{dir}/dragging.png")).unwrap();
    mouse(&mut h, bar.centre() - Vec2::new(20.0, 0.0), false);
    assert!(h.engine.timeline.controls.speed < 0.75, "{}", h.engine.timeline.controls.speed);
    click(&mut h, bar.centre());
    h.save_output(format!("{dir}/typing_selected.png")).unwrap();
    h.engine.input.type_text("0.2");
    h.step();
    h.save_output(format!("{dir}/typing.png")).unwrap();
    key(&mut h, Key::Enter, "");
    assert_eq!(h.engine.timeline.controls.speed, 0.2);
}

#[test]
fn the_side_row_moves_the_panel_to_the_left_and_the_right_is_the_games() {
    let mut h = game();
    assert_eq!(h.engine.tune_side(), TuneSide::Right);
    let side = rect(&h, "side");
    assert!(rect(&h, "save").min.x > 0.0, "the panel starts on the right");
    click(&mut h, side.min + Vec2::new(side.size.x * 0.75, side.size.y * 0.5));
    h.step();
    assert_eq!(h.engine.tune_side(), TuneSide::Left, "the right half of the row steps to left");
    let save = rect(&h, "save");
    assert!(save.min.x < 100.0, "the panel stands against the left edge");
    let (presses, releases) = (h.engine.game.presses, h.engine.game.releases);
    click(&mut h, save.centre() + Vec2::new(save.size.x + 100.0, 0.0));
    assert_eq!((h.engine.game.presses, h.engine.game.releases), (presses + 1, releases + 1), "a click where the panel was is the game's");
    let heading = rect(&h, "debug");
    click(&mut h, heading.centre());
    assert_eq!((h.engine.game.presses, h.engine.game.releases), (presses + 1, releases + 1), "a click over the panel on the left is not");
    let side = rect(&h, "side");
    click(&mut h, side.min + Vec2::new(side.size.x * 0.25, side.size.y * 0.5));
    h.step();
    assert_eq!(h.engine.tune_side(), TuneSide::Right, "and the left half steps back");
}

#[test]
fn the_tab_row_stays_put_while_the_tuning_tab_scrolls() {
    let mut h = game();
    assert_eq!(h.engine.tune_tab(), TuneTab::Tuning, "the tuning tab is chosen at first");
    let tab = rect(&h, "tab.tuning");
    assert!(tab.min.y < rect(&h, "save").min.y, "the tab row is at the top, above the save row");
    for group in ["view", "debug", "light", "global illumination"] {
        if let Some(heading) = h.engine.tune_widget_rect(group) {
            click(&mut h, heading.centre());
        }
    }
    h.engine.input.mouse_window = rect(&h, "save").centre();
    h.engine.input.scroll(-3.0);
    h.step();
    h.step();
    assert_eq!(rect(&h, "tab.tuning"), tab, "the tab row does not scroll with the values");
    assert!(h.engine.tune_widget_rect("save").is_none(), "but the save row scrolled away under it");
    assert_eq!(h.engine.game.presses, 0, "the game saw none of it");
}

#[cfg(feature = "tiled")]
#[test]
fn a_click_on_a_tab_switches_the_panel_and_the_choice_outlasts_closing_it() {
    let mut h = game();
    let tab = rect(&h, "tab.objects");
    click(&mut h, tab.centre());
    assert_eq!(h.engine.tune_tab(), TuneTab::Objects);
    assert!(h.engine.tune_widget_rect("save").is_none(), "the tuning rows are not drawn on the objects tab");
    assert!(h.engine.tune_widget_rect("tab.tuning").is_some(), "the tab row is");
    let g = &h.engine.game;
    assert_eq!((g.presses, g.releases, g.held), (0, 0, 0), "the game saw no press on the tab row");
    assert!(!recorded_left(&h), "nor did the recording");
    h.engine.set_tune_panel(false);
    h.step();
    h.engine.set_tune_panel(true);
    h.step();
    assert_eq!(h.engine.tune_tab(), TuneTab::Objects, "closing and opening the panel keeps the tab");
    assert!(h.engine.tune_widget_rect("save").is_none());
    let tab = rect(&h, "tab.tuning");
    click(&mut h, tab.centre());
    assert_eq!(h.engine.tune_tab(), TuneTab::Tuning);
    assert!(h.engine.tune_widget_rect("save").is_some(), "the tuning rows are back");
    assert_eq!(h.engine.game.presses, 0);
}

#[test]
fn a_hotkey_let_go_before_the_frame_still_opens_and_closes_it() {
    let mut cfg = Config::new("tune taps");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 4, Watcher::init).unwrap();
    h.engine.input.set_key(Key::F3, true);
    h.engine.input.set_key(Key::F3, false);
    h.step();
    assert!(h.engine.tune_panel_open(), "F3 down and up between two frames opens it");
    h.engine.input.set_key(Key::F3, true);
    h.engine.input.release_keyboard_and_mouse();
    h.step();
    assert!(!h.engine.tune_panel_open(), "a press whose release came from the window losing focus closes it");
    for b in [PadButton::Select, PadButton::Start] {
        h.engine.input.set_pad_button(b, true);
    }
    for b in [PadButton::Select, PadButton::Start] {
        h.engine.input.set_pad_button(b, false);
    }
    h.step();
    assert!(h.engine.tune_panel_open(), "Select with Start tapped between two frames opens it");
    h.engine.input.set_pad_button(PadButton::Select, true);
    h.step();
    assert!(h.engine.tune_panel_open(), "Select alone does nothing");
    h.engine.input.set_pad_button(PadButton::Start, true);
    h.engine.input.set_pad_button(PadButton::Start, false);
    h.step();
    assert!(!h.engine.tune_panel_open(), "Start tapped while Select is held closes it");
}

#[derive(Clone)]
struct Sky<const DAY: bool>;

impl<const DAY: bool> Sky<DAY> {
    fn init(ctx: &mut Ctx) -> Self {
        if DAY {
            ctx.weather.set_day(0.5, 6000);
        }
        Sky
    }
}

impl<const DAY: bool> Game for Sky<DAY> {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

fn sky<const DAY: bool>() -> HeadlessGame<Sky<DAY>> {
    let mut cfg = Config::new("tune sky");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 4, Sky::<DAY>::init).unwrap();
    h.engine.enable_time_controls(300);
    h.engine.set_tune_panel(true);
    for _ in 0..120 {
        h.step();
    }
    h
}

fn differing(a: &[u8], b: &[u8]) -> usize {
    a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| p != q).count()
}

#[test]
fn bloom_through_panel() {
    let mut h = showcase::headless().unwrap();
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    for _ in 0..40 {
        h.step();
    }
    h.engine.pause();
    h.engine.set_tune_panel(true);
    h.step();
    unfold(&mut h, "glow and trails");
    let before = h.engine.renderer.read_final().2;
    h.step();
    assert_eq!(differing(&before, &h.engine.renderer.read_final().2), 0, "paused, the picture stands still");
    let bar = rect(&h, "bloom");
    let start = h.engine.renderer.settings.bloom;
    drag(&mut h, bar.centre(), bar.centre() + Vec2::new(60.0, 0.0));
    let after = h.engine.renderer.read_final().2;
    assert!(h.engine.renderer.settings.bloom > start + 1.0, "bloom went from {start} to {}", h.engine.renderer.settings.bloom);
    assert!(differing(&before, &after) > 100, "the picture changed: {} pixels", differing(&before, &after));
}

#[test]
fn gust_is_not_state_and_is_the_weathers_while_it_runs() {
    let mut h = sky::<false>();
    h.engine.pause();
    h.step();
    unfold(&mut h, "gusts");
    let hash = h.engine.state_hash();
    let range = h.engine.history_range();
    let bar = rect(&h, "gust");
    drag(&mut h, bar.centre(), bar.centre() + Vec2::new(40.0, 0.0));
    assert!(h.engine.renderer.settings.gust > 0.1, "gust went to {}", h.engine.renderer.settings.gust);
    assert_eq!(h.engine.state_hash(), hash, "gust is a look: the state hash does not move");
    assert_eq!(h.engine.history_range().map(|r| r.0), range.map(|r| r.0));

    let mut h = sky::<true>();
    h.engine.pause();
    h.step();
    h.engine.scrub_by(-60).unwrap();
    h.step();
    unfold(&mut h, "gusts");
    unfold(&mut h, "world");
    let (range, wind, gust) = (h.engine.history_range(), h.engine.renderer.settings.wind, h.engine.renderer.settings.gust);
    for key in ["gust", "wind"] {
        let row = rect(&h, key);
        drag(&mut h, row.centre(), row.centre() + Vec2::new(40.0, 0.0));
    }
    assert_eq!((h.engine.renderer.settings.wind, h.engine.renderer.settings.gust), (wind, gust), "read-only while the weather runs");
    assert_eq!(h.engine.history_range(), range, "nothing was committed");
}

#[test]
fn a_state_edit_at_a_scrubbed_moment_drops_the_future() {
    let mut h = sky::<true>();
    let present = h.engine.time.tick;
    h.engine.scrub_by(-60).unwrap();
    h.step();
    let shown = h.engine.time.tick;
    assert!(shown < present && h.engine.history_range().unwrap().1 >= present, "scrubbed back with the future kept");
    assert!(h.engine.input_log().unwrap().end_tick() >= present);
    unfold(&mut h, "world");
    let bar = rect(&h, "time_of_day");
    let before = h.engine.weather.time_of_day().unwrap();
    mouse(&mut h, bar.centre(), true);
    mouse(&mut h, bar.centre() + Vec2::new(40.0, 0.0), true);
    let live = h.engine.weather.time_of_day().unwrap();
    assert!(live > before + 0.1, "the value shows while the drag lasts: {before} to {live}");
    assert!(h.engine.history_range().unwrap().1 >= present, "but is not recorded until the gesture ends");
    mouse(&mut h, bar.centre() + Vec2::new(40.0, 0.0), false);
    assert_eq!(h.engine.history_range().unwrap().1, shown, "the recorded future is gone");
    assert_eq!(h.engine.input_log().unwrap().end_tick(), shown, "and so is the recorded input");
    assert!(h.engine.replay_recorded().is_err(), "nothing left to replay");
    let edited = h.engine.weather.time_of_day().unwrap();
    h.engine.resume();
    for _ in 0..10 {
        h.step();
    }
    let now = h.engine.weather.time_of_day().unwrap();
    assert_eq!(h.engine.time.tick, shown + 10, "play goes on from the edited moment");
    assert!(now > edited && now - edited < 0.01, "and from the edited time of day: {edited} to {now}");
    assert_eq!(h.engine.history_range().unwrap().1, h.engine.time.tick - 1);
}

#[test]
fn edit_state_twice_changes_nothing_more() {
    let mut h = sky::<true>();
    h.engine.scrub_by(-40).unwrap();
    h.engine.play_input(h.engine.input_log().unwrap().clone());
    let sum = |h: &HeadlessGame<Sky<true>>| (h.engine.state_hash(), h.engine.history_range(), h.engine.input_log().map(|l| (l.start_tick(), l.end_tick())), h.engine.playing_input(), h.engine.replaying());
    let tick = h.engine.edit_state(|e| {
        e.weather.set_day(0.1, 6000);
        e.time.tick
    });
    let once = sum(&h);
    assert_eq!(once.1.unwrap().1, tick, "the history ends at the edit");
    assert_eq!(once.2.unwrap().1, tick, "so does the input log");
    assert!(!once.3, "playback stopped");
    h.engine.edit_state(|_| {});
    assert_eq!(sum(&h), once, "a second edit_state changes nothing");
}

#[test]
fn switches_and_choices_commit_at_once_and_open_their_rows() {
    let mut h = sky::<true>();
    let present = h.engine.time.tick;
    h.engine.scrub_by(-30).unwrap();
    h.step();
    let shown = h.engine.time.tick;
    unfold(&mut h, "world");
    let choice = rect(&h, "weather");
    let was = h.engine.weather.state();
    click(&mut h, choice.min + Vec2::new(choice.size.x * 0.9, choice.size.y * 0.5));
    assert_ne!(h.engine.weather.state(), was, "a click on the right half steps the weather on");
    assert!(shown < present && h.engine.history_range().unwrap().1 == shown, "and the click is recorded as it ends");

    unfold(&mut h, "global illumination");
    assert!(h.engine.tune_widget_rect("gi.cascades").is_none(), "no cascade rows while it is off");
    let gi = rect(&h, "gi");
    click(&mut h, gi.min + Vec2::new(gi.size.x * 0.9, gi.size.y * 0.5));
    assert!(matches!(h.engine.renderer.settings.gi, Gi::RadianceCascades { .. }));
    h.step();
    assert!(h.engine.tune_widget_rect("gi.cascades").is_some(), "its rows appear once it is on");

    unfold(&mut h, "fluid settings");
    assert!(h.engine.tune_widget_rect("fluid.half").is_none());
    let fluid = rect(&h, "fluid");
    click(&mut h, fluid.centre());
    assert!(h.engine.renderer.settings.fluid.is_some());
    h.step();
    assert!(h.engine.tune_widget_rect("fluid.look.hot").is_some());
}

#[test]
fn pictures_of_each_group_over_the_light_exhibit() {
    let dir = "target/shots/63c";
    std::fs::create_dir_all(dir).unwrap();
    let mut h = showcase::headless().unwrap();
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    for _ in 0..40 {
        h.step();
    }
    h.engine.pause();
    key(&mut h, Key::F3, "");
    for (name, rows) in [
        ("light", "light"),
        ("global illumination", "global_illumination"),
        ("glow and trails", "glow_and_trails"),
        ("dither", "dither"),
        ("gusts", "gusts"),
        ("fluid settings", "fluid_off"),
        ("world", "world_weather_off"),
        ("view", "view"),
        ("debug", "debug"),
    ] {
        unfold(&mut h, name);
        h.engine.input.mouse_window = Vec2::new(200.0, 200.0);
        h.step();
        h.save_output(format!("{dir}/{rows}.png")).unwrap();
        if name == "fluid settings" {
            let on = rect(&h, "fluid");
            click(&mut h, on.centre());
            h.engine.input.mouse_window = Vec2::new(200.0, 200.0);
            h.step();
            h.save_output(format!("{dir}/fluid_on.png")).unwrap();
        }
        if name == "world" {
            h.engine.edit_state(|e| e.weather.set_day(0.3, 6000));
            h.step();
            h.save_output(format!("{dir}/world_day_clock.png")).unwrap();
        }
        unfold(&mut h, name);
    }
}

/// Scrubs back, then drags the time of day and holds the button: the edit shows and is not yet
/// recorded. Returns the tick shown and the time of day the drag set.
fn dragging_time_of_day(h: &mut HeadlessGame<Sky<true>>) -> (u64, f32) {
    let present = h.engine.time.tick;
    h.engine.scrub_by(-60).unwrap();
    h.step();
    unfold(h, "world");
    let bar = rect(h, "time_of_day");
    mouse(h, bar.centre(), true);
    mouse(h, bar.centre() + Vec2::new(40.0, 0.0), true);
    assert!(h.engine.history_range().unwrap().1 >= present, "not recorded while the drag lasts");
    (h.engine.time.tick, h.engine.weather.time_of_day().unwrap())
}

#[test]
fn a_state_drag_the_panel_closes_under_is_recorded() {
    let close: [fn(&mut HeadlessGame<Sky<true>>); 3] = [
        |h| key(h, Key::F3, ""),
        |h| h.engine.set_tune_panel(false),
        |h| {
            h.engine.input.release_keyboard_and_mouse();
            h.step();
        },
    ];
    for (i, close) in close.into_iter().enumerate() {
        let mut h = sky::<true>();
        let (shown, live) = dragging_time_of_day(&mut h);
        close(&mut h);
        assert_eq!(h.engine.history_range().unwrap().1, shown, "way {i}: the edit is the present of the history");
        assert_eq!(h.engine.input_log().unwrap().end_tick(), shown, "way {i}: and the recorded input after it is gone");
        assert_eq!(h.engine.weather.time_of_day().unwrap(), live, "way {i}: with the dragged value");
        h.engine.scrub_by(-1).unwrap();
        h.engine.scrub_by(1).unwrap();
        assert_eq!(h.engine.weather.time_of_day().unwrap(), live, "way {i}: which scrubbing comes back to");
    }
}

#[test]
fn the_showcases_scripted_run_opens_the_panel_changes_a_lamp_and_saves() {
    let run = showcase::tuning_pictures("target/shots/63g").unwrap();
    assert!(run.on_left, "the side row moved the panel off the lamps");
    assert!(run.radius_after > run.radius_before, "{run:?}");
    assert_eq!(run.saved as f32, run.radius_after, "the saved file holds the change: {run:?}");
    assert!(run.changed > 1000, "the picture moved: {run:?}");
}

#[test]
fn the_wind_dragged_up_where_the_showcase_begins_blows_the_embers_sparks() {
    let (wind, changed) = showcase::wind_pictures("target/verify/wind-fix").unwrap();
    assert_eq!(wind, 2.0, "the drag took the wind to the top of its bar");
    assert!(changed > 500, "the wind moved {changed} pixels of the light exhibit");
}
