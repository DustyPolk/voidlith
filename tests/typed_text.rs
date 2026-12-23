//! Deterministic typed/IME text input, `InputLog` recording/replay, `BugReport` replay,
//! and `TextField` editing through `HeadlessGame` (SPEC.md section 16.1).

use voidlith::headless::HeadlessGame;
use voidlith::input::{InputLog, TextField};
use voidlith::prelude::*;

#[derive(Clone)]
struct NameEntry {
    field: TextField,
    marker: ActorId,
    seen_per_tick: Vec<String>,
}

impl NameEntry {
    fn init(ctx: &mut Ctx) -> Self {
        let marker = ctx.actors.spawn(Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(8.0, 8.0)) }).unwrap();
        NameEntry { field: TextField::with_max_chars(16), marker, seen_per_tick: Vec::new() }
    }
}

impl Game for NameEntry {
    fn update(&mut self, ctx: &mut Ctx) {
        self.seen_per_tick.push(ctx.input.text().to_string());
        if self.field.update(ctx.input) {
            // Drive simulation state from the edited text so `Engine::state_hash()` reflects
            // every single edit and cursor move deterministically.
            let mut h = voidlith::sim::StateHash::new();
            self.field.hash_into(&mut h);
            let step = (h.finish() % 13) as f32 + 1.0;
            if let Some(a) = ctx.actors.get_mut(self.marker) {
                a.pos.x += step;
                a.pos.y = self.field.char_count() as f32 * 2.0 + self.field.cursor_char() as f32 * 0.25;
            }
        }
    }

    fn draw(&self, _: &mut Frame) {}

    #[cfg(feature = "save")]
    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        #[derive(serde::Serialize)]
        struct Dto<'a> {
            text: &'a str,
            cursor_char: usize,
            marker: f64,
        }
        let dto = Dto { text: self.field.text(), cursor_char: self.field.cursor_char(), marker: self.marker.to_number() };
        Ok(Some(voidlith::save::to_json(&dto)?))
    }

    #[cfg(feature = "save")]
    fn load_state(&mut self, _game_version: &str, bytes: &[u8]) -> Result<(), String> {
        #[derive(serde::Deserialize)]
        struct Dto {
            text: String,
            cursor_char: usize,
            marker: f64,
        }
        let dto: Dto = voidlith::save::from_json(bytes)?;
        self.field.set_text(&dto.text);
        self.field.set_cursor_char(dto.cursor_char);
        self.marker = ActorId::from_number(dto.marker);
        Ok(())
    }
}

fn game() -> HeadlessGame<NameEntry> {
    let mut cfg = Config::new("typed-text-test");
    cfg.audio = false;
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 16, max_particles: 1024, ..Default::default() };
    HeadlessGame::without_gpu(&cfg, 1, NameEntry::init).unwrap()
}

fn run_editing_script(h: &mut HeadlessGame<NameEntry>, hashes: &mut Vec<u64>) {
    let mut step = |h: &mut HeadlessGame<NameEntry>| {
        h.step();
        hashes.push(h.engine.state_hash());
    };

    // Tick 0: inject multi-byte Unicode text via Input::type_text.
    h.engine.input.type_text("Ünï 名前");
    step(h);
    assert_eq!(h.engine.game.field.text(), "Ünï 名前");

    // Tick 1: idle tick — typed text must not repeat.
    step(h);
    assert_eq!(h.engine.game.field.text(), "Ünï 名前");

    // Tick 2: move left once (before '前'), then Tick 3: insert '★'.
    h.engine.input.set_key(Key::Left, true);
    step(h);
    h.engine.input.set_key(Key::Left, false);
    h.engine.input.type_text("★");
    step(h);
    assert_eq!(h.engine.game.field.text(), "Ünï 名★前");

    // Tick 4: Home + Delete removes 'Ü'.
    h.engine.input.set_key(Key::Home, true);
    h.engine.input.set_key(Key::Delete, true);
    step(h);
    h.engine.input.set_key(Key::Home, false);
    h.engine.input.set_key(Key::Delete, false);
    assert_eq!(h.engine.game.field.text(), "nï 名★前");

    // Tick 5: insert 'Ü' back at cursor 0.
    h.engine.input.type_text("Ü");
    step(h);
    assert_eq!(h.engine.game.field.text(), "Ünï 名★前");

    // Tick 6: End + Backspace removes '前'.
    h.engine.input.set_key(Key::End, true);
    h.engine.input.set_key(Key::Backspace, true);
    step(h);
    h.engine.input.set_key(Key::End, false);
    h.engine.input.set_key(Key::Backspace, false);
    assert_eq!(h.engine.game.field.text(), "Ünï 名★");

    // Tick 7: type '前' and '!' to finish.
    h.engine.input.type_text("前!");
    step(h);
    assert_eq!(h.engine.game.field.text(), "Ünï 名★前!");
}

#[test]
fn typed_text_session_records_and_replays_to_identical_text_and_state_hash() {
    let mut h = game();
    h.engine.record_input(64);
    let mut recorded_hashes = Vec::new();
    run_editing_script(&mut h, &mut recorded_hashes);

    let expected_text = h.engine.game.field.text().to_string();
    let expected_cursor = h.engine.game.field.cursor();
    let expected_per_tick = h.engine.game.seen_per_tick.clone();
    assert_eq!(expected_text, "Ünï 名★前!");
    assert_eq!(expected_per_tick, ["Ünï 名前", "", "", "★", "", "Ü", "", "前!"]);

    // Serialize through VLINPUT2 bytes and reload.
    let log = h.engine.stop_recording().unwrap();
    assert_eq!(log.text_at(0), "Ünï 名前");
    assert_eq!(log.text_at(1), "");
    assert_eq!(log.text_at(3), "★");
    assert_eq!(log.text_at(5), "Ü");
    assert_eq!(log.text_at(7), "前!");
    let reloaded = InputLog::from_bytes(&log.to_bytes()).unwrap();
    assert_eq!(reloaded, log);

    // Replay in a fresh engine while injecting stray live text that replay must ignore.
    let mut replay = game();
    replay.engine.play_input(reloaded);
    for (tick, &expected_hash) in recorded_hashes.iter().enumerate() {
        assert!(replay.engine.playing_input(), "expected replay active at tick {tick}");
        replay.engine.input.type_text("NOISE");
        replay.step();
        assert_eq!(replay.engine.state_hash(), expected_hash, "state_hash diverged at tick {tick}");
    }
    assert!(!replay.engine.playing_input());
    assert_eq!(replay.engine.game.field.text(), expected_text);
    assert_eq!(replay.engine.game.field.cursor(), expected_cursor);
    assert_eq!(replay.engine.game.seen_per_tick, expected_per_tick);
}

#[cfg(feature = "bugs")]
#[test]
fn bug_report_replays_typed_text_identically() {
    use voidlith::engine::bugs::BugReport;

    let mut h = game();
    h.engine.keep_bugs(4); // 240 ticks -> checkpoint interval 120 ticks
    h.step_ticks(130); // ensure a rolling checkpoint completes before we type

    let mut hashes = Vec::new();
    run_editing_script(&mut h, &mut hashes);
    let expected_text = h.engine.game.field.text().to_string();
    let expected_cursor = h.engine.game.field.cursor();
    let expected_hash = h.engine.state_hash();
    let trigger_played = h.engine.time.played();

    let report = h.engine.capture_bug_report().unwrap();
    let reloaded = BugReport::from_bytes(&report.to_bytes().unwrap()).unwrap();
    assert!(reloaded.diagnostics.checkpoint_played < trigger_played, "expected trailing input covering typed edits");

    let mut fresh = game();
    let final_played = fresh.engine.replay_bug_report(&reloaded).unwrap();
    assert_eq!(final_played, trigger_played);
    assert_eq!(fresh.engine.game.field.text(), expected_text);
    assert_eq!(fresh.engine.game.field.cursor(), expected_cursor);
    assert_eq!(fresh.engine.state_hash(), expected_hash);
}

#[cfg(all(feature = "debug-overlay", feature = "rewind"))]
#[test]
fn debug_panel_typing_withholds_text_from_game() {
    let mut cfg = Config::new("panel-text-withhold");
    cfg.audio = false;
    cfg.gfx = GfxConfig { virtual_size: (320, 180), guard: 8, max_sprites: 16, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::without_gpu(&cfg, 4, NameEntry::init).unwrap();
    h.engine.enable_time_controls(60);
    h.engine.set_tune_panel(true);
    h.step();

    // Typing while panel is open but NOT typing still reaches the game.
    h.engine.input.type_text("ok");
    h.step();
    assert_eq!(h.engine.game.field.text(), "ok");

    // Unfold the debug group and click `debug_speed` to enter panel typing mode.
    let heading = h.engine.tune_widget_rect("debug").expect("panel drew debug group");
    h.engine.input.mouse_window = heading.centre();
    h.engine.input.set_mouse_button(MouseButton::Left, true);
    h.step();
    h.engine.input.set_mouse_button(MouseButton::Left, false);
    h.step();

    let bar = h.engine.tune_widget_rect("debug_speed").expect("panel drew debug_speed slider");
    h.engine.input.mouse_window = bar.centre();
    h.engine.input.set_mouse_button(MouseButton::Left, true);
    h.step();
    h.engine.input.set_mouse_button(MouseButton::Left, false);
    h.step();

    h.engine.input.type_text("0.5");
    h.step();
    assert_eq!(h.engine.game.field.text(), "ok", "panel typing must withhold text from the game");
}
