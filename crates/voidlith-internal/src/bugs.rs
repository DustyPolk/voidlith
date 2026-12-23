//! One-file bug reports (SPEC.md section 18.6, ADR-0004): bundles a recent rolling `WorldSave`
//! checkpoint, the trailing `InputLog` from that checkpoint to the trigger tick, and diagnostic
//! metadata (versions, platform, GPU adapter, and non-destructive error sink snapshots) into a
//! single compressed `.vlbug` container.
//!
//! Shares the rolling async `CheckpointRing` and bounded `InputLog` with `Engine::keep_clips`.
//! Zero per-frame cost and zero heap allocations when `Engine::keep_bugs` is off (rule R9).

use crate::engine::{Engine, Game};
use crate::input::{InputLog, Key};
use crate::save::WorldSave;
use crate::save::io::{FLAG_BUG_REPORT, FLAG_HAS_GAME_STATE, FLAG_HAS_GPU, SaveHeader, SaveKind, decode_container, encode_container, peek_header_bytes, write_file_atomic};
pub use voidlith_sim::save_container::BugDiagnostics;
use voidlith_sim::save_container::{TAG_DIAG, TAG_INPT, read_bug_input};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// How many displayed frames the line about a saved or failed bug report stays on screen.
const MESSAGE_FRAMES: u32 = 240;

/// The key that saves a bug report (F4 by default, avoiding `TimeKeys` F5-F11 and
/// `ClipKeys` F12). Read once per displayed frame, including while paused.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BugKeys {
    /// Saves a bug report under `Bugs::dir` (`bugs/bug-NNN.vlbug`).
    pub save: Key,
}

impl Default for BugKeys {
    fn default() -> Self {
        BugKeys { save: Key::F4 }
    }
}

/// Deferred tick-end bug report request queued via `Ctx::save_bug_report` or `Ctx::save_bug_report_to`.
#[derive(Clone, Debug)]
pub(crate) enum BugRequest {
    Auto,
    To(PathBuf),
}

/// Bug report configuration and status held on `Engine::bugs`.
///
/// Inactive by default (`kept == 0`): zero per-frame allocations and zero checkpoint overhead
/// until `Engine::keep_bugs` is called (rule R9). Direct calls (`Engine::save_bug_report` and
/// `Ctx::save_bug_report_to`) still work when rolling checkpoints are off by capturing an
/// immediate `WorldSave` snapshot.
pub struct Bugs {
    /// The hotkey (F4 by default), or `None` for no hotkey.
    pub keys: Option<BugKeys>,
    /// Folder where automatic bug reports (`bug-NNN.vlbug`) are written: `"bugs"` by default.
    /// A relative folder is beside the game when it runs in its source folder; anywhere else
    /// it is under the player's folder, and with no player folder the report is refused.
    pub dir: PathBuf,
    pub(crate) refused: Option<String>,
    /// Rolling window kept for bug reports, in ticks; 0 while off.
    kept: u64,
    /// Status line shown on the debug layer (`BUG SAVED: ...` / `BUG NOT SAVED: ...`).
    message: String,
    message_frames: u32,
    /// Result of the most recent bug report save, if any.
    pub last: Option<Result<PathBuf, String>>,
}

impl Default for Bugs {
    fn default() -> Self {
        Bugs {
            keys: Some(BugKeys::default()),
            dir: PathBuf::from("bugs"),
            refused: None,
            kept: 0,
            message: String::new(),
            message_frames: 0,
            last: None,
        }
    }
}

/// A self-contained `.vlbug` bug report: uncompressed header, recent `WorldSave` checkpoint,
/// trailing `InputLog` leading up to the bug tick, and diagnostic metadata.
#[derive(Clone, Debug)]
pub struct BugReport {
    pub header: SaveHeader,
    pub checkpoint: WorldSave,
    pub input: InputLog,
    pub diagnostics: BugDiagnostics,
}

impl BugReport {
    /// Encodes this bug report into the hybrid compressed `.vlbug` container format.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        let input_bytes = self.input.to_bytes();
        let diag_bytes = serde_json::to_vec(&self.diagnostics).map_err(|e| format!("failed to serialize bug report DIAG JSON: {e}"))?;
        encode_container(SaveKind::BugReport, &self.checkpoint, &[(TAG_INPT, &input_bytes), (TAG_DIAG, &diag_bytes)])
    }

    /// Decodes and strictly validates a `.vlbug` byte slice into a `BugReport` (rule R10).
    ///
    /// Refuses wrong magic (e.g. `.vlsave` files), unsupported format versions, CRC32 mismatches,
    /// truncated/corrupt streams, missing or duplicate `INPT`/`DIAG` sections, and inconsistent
    /// checkpoint/input tick ranges without panicking.
    pub fn from_bytes(bytes: &[u8]) -> Result<BugReport, String> {
        let (header, checkpoint, extras) = decode_container(bytes, SaveKind::BugReport)?;
        let mut inpt_sec: Option<&[u8]> = None;
        let mut diag_sec: Option<&[u8]> = None;
        for (tag, data) in &extras {
            match *tag {
                TAG_INPT => {
                    if inpt_sec.is_some() {
                        return Err("duplicate 'INPT' section in bug report".into());
                    }
                    inpt_sec = Some(data.as_slice());
                }
                TAG_DIAG => {
                    if diag_sec.is_some() {
                        return Err("duplicate 'DIAG' section in bug report".into());
                    }
                    diag_sec = Some(data.as_slice());
                }
                _ => {}
            }
        }
        let inpt_bytes = inpt_sec.ok_or("bug report is missing required 'INPT' section")?;
        let diag_bytes = diag_sec.ok_or("bug report is missing required 'DIAG' section")?;
        let input = read_bug_input(inpt_bytes)?;
        let diagnostics: BugDiagnostics = serde_json::from_slice(diag_bytes).map_err(|e| format!("corrupt 'DIAG' section in bug report: {e}"))?;

        if diagnostics.checkpoint_tick != checkpoint.tick() || diagnostics.checkpoint_played != checkpoint.played() {
            return Err(format!(
                "bug report DIAG checkpoint clocks (tick {}, played {}) do not match embedded checkpoint (tick {}, played {})",
                diagnostics.checkpoint_tick,
                diagnostics.checkpoint_played,
                checkpoint.tick(),
                checkpoint.played()
            ));
        }
        if diagnostics.trigger_played < checkpoint.played() {
            return Err(format!(
                "bug report trigger_played {} precedes checkpoint_played {}",
                diagnostics.trigger_played,
                checkpoint.played()
            ));
        }
        if input.is_empty() {
            if diagnostics.trigger_played != checkpoint.played() {
                return Err(format!(
                    "bug report has empty 'INPT' section, but trigger_played {} != checkpoint_played {}",
                    diagnostics.trigger_played,
                    checkpoint.played()
                ));
            }
        } else if input.start_tick() != checkpoint.played() || input.end_tick() != diagnostics.trigger_played {
            return Err(format!(
                "bug report 'INPT' range [{}..{}) does not match checkpoint_played {}..trigger_played {}",
                input.start_tick(),
                input.end_tick(),
                checkpoint.played(),
                diagnostics.trigger_played
            ));
        }

        Ok(BugReport { header, checkpoint, input, diagnostics })
    }

    /// Encodes and atomically writes this bug report to `path` via `<path>.tmp` + rename.
    pub fn write_file(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let bytes = self.to_bytes()?;
        write_file_atomic(path.as_ref(), &bytes)
    }

    /// Reads and validates a `.vlbug` bug report file from `path` (rule R10).
    pub fn load(path: impl AsRef<Path>) -> Result<BugReport, String> {
        let path = path.as_ref();
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        BugReport::from_bytes(&bytes).map_err(|e| format!("{}: {e}", path.display()))
    }
}

static LAST_PANIC: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn watch_panics() {
    let earlier = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Ok(mut last) = LAST_PANIC.lock() {
            *last = Some(info.to_string());
        }
        earlier(info);
    }));
}

/// First unused `bug-NNN.vlbug` path under `dir`, creating `dir` if needed.
fn next_bug_path(dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for n in 1..10_000 {
        let path = dir.join(format!("bug-{n:03}.vlbug"));
        if !path.exists() {
            return Ok(path);
        }
    }
    Err(format!("{} holds 9,999 bug reports already", dir.display()))
}

impl crate::engine::EngineHost<'_> {
    pub(crate) fn keep_bugs(&mut self, seconds: u32) {
        if self.in_clip_worker() {
            return;
        }
        self.bugs.kept = seconds as u64 * self.sim.time.tick_rate as u64;
        self.timeline_core.set_bugs_retention(seconds > 0, self.sim.time.tick_rate as usize * 60);
        self.checkpoints.set_bugs_window(self.bugs.kept, self.sim.time.played());
    }

    fn capture_bug_report_encoded(&mut self, game: &dyn crate::engine::GameDyn, panic: Option<String>) -> Result<(BugReport, Vec<u8>), String> {
        let now_tick = self.sim.time.tick;
        let mut now_played = self.sim.time.played();
        if panic.is_some()
            && let Some(log) = self.timeline_core.input_log()
        {
            now_played = now_played.max(log.end_tick());
        }

        let rolling = self.timeline_core.input_log().and_then(|log| {
            let covers = |cp: &&WorldSave| cp.played() >= log.start_tick() && cp.played() <= now_played && (cp.played() == now_played || log.end_tick() >= now_played);
            self.checkpoints
                .iter_rev()
                .find(|cp| cp.played() < now_played && covers(cp))
                .or_else(|| self.checkpoints.iter_rev().find(|cp| covers(cp)))
                .cloned()
        });

        let (checkpoint, input) = if let Some(cp) = rolling {
            let cp_played = cp.played();
            let trailing = if cp_played == now_played {
                InputLog::empty_at(cp_played)
            } else {
                let mut log = self.timeline_core.input_log().expect("rolling checkpoint came from active input log").clone();
                log.drop_from(now_played);
                log.drop_before(cp_played);
                log
            };
            (cp, trailing)
        } else {
            let cp = self.save_world(game)?;
            now_played = cp.played();
            let trailing = InputLog::empty_at(now_played);
            (cp, trailing)
        };

        #[cfg(feature = "lua")]
        let script_errors = self.scripts.errors();
        #[cfg(not(feature = "lua"))]
        let script_errors = Vec::new();

        let diagnostics = BugDiagnostics {
            engine_version: env!("CARGO_PKG_VERSION").to_string(),
            game_version: self.config.save_version.clone(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            adapter_name: self.renderer.adapter_name().to_string(),
            checkpoint_tick: checkpoint.tick(),
            checkpoint_played: checkpoint.played(),
            trigger_tick: now_tick,
            trigger_played: now_played,
            asset_errors: self.assets.errors().to_vec(),
            script_errors,
            tuning_errors: self.tuning.errors().to_vec(),
            shader_errors: self.renderer.shader_errors().to_vec(),
            panic,
            input_error: self.timeline_core.input_log().and_then(InputLog::error),
        };

        let mut flags = FLAG_BUG_REPORT;
        if checkpoint.gpu.is_some() {
            flags |= FLAG_HAS_GPU;
        }
        if checkpoint.game_state.is_some() {
            flags |= FLAG_HAS_GAME_STATE;
        }
        let mut report = BugReport {
            header: SaveHeader {
                kind: SaveKind::BugReport,
                format_version: checkpoint.format_version,
                flags,
                tick: checkpoint.tick(),
                played: checkpoint.played(),
                game_version: checkpoint.game_version.clone(),
                payload_crc32: 0,
            },
            checkpoint,
            input,
            diagnostics,
        };
        let encoded = report.to_bytes()?;
        report.header = peek_header_bytes(&encoded)?;
        Ok((report, encoded))
    }

    pub(crate) fn capture_bug_report(&mut self, game: &dyn crate::engine::GameDyn) -> Result<BugReport, String> {
        self.capture_bug_report_encoded(game, None).map(|(report, _)| report)
    }

    fn record_bug_outcome(&mut self, result: Result<PathBuf, String>) -> Result<PathBuf, String> {
        self.bugs.message = match &result {
            Ok(path) => format!("BUG SAVED: {}", path.display()),
            Err(why) => format!("BUG NOT SAVED: {why}"),
        };
        eprintln!("voidlith: {}", self.bugs.message);
        self.bugs.message_frames = MESSAGE_FRAMES;
        self.bugs.last = Some(result.clone());
        result
    }

    pub(crate) fn record_bug_load_error(&mut self, err: String) {
        self.bugs.message = format!("BUG NOT LOADED: {err}");
        eprintln!("voidlith: {}", self.bugs.message);
        self.bugs.message_frames = MESSAGE_FRAMES;
        self.bugs.last = Some(Err(err));
    }

    pub(crate) fn save_bug_report(&mut self, game: &dyn crate::engine::GameDyn, path: &Path) -> Result<PathBuf, String> {
        let path_buf = path.to_path_buf();
        let res = self
            .capture_bug_report_encoded(game, None)
            .and_then(|(_, encoded)| crate::save::io::write_file_atomic(&path_buf, &encoded))
            .map(|()| path_buf);
        self.record_bug_outcome(res)
    }

    fn next_auto_bug_path(&self) -> Result<PathBuf, String> {
        match &self.bugs.refused {
            Some(why) if self.bugs.dir.is_relative() => Err(why.clone()),
            _ => next_bug_path(&self.bugs.dir),
        }
    }

    pub(crate) fn save_bug_report_auto(&mut self, game: &dyn crate::engine::GameDyn) -> Result<PathBuf, String> {
        let path = match self.next_auto_bug_path() {
            Ok(path) => path,
            Err(why) => return self.record_bug_outcome(Err(why)),
        };
        self.save_bug_report(game, &path)
    }

    pub(crate) fn save_panic_report(&mut self, game: &dyn crate::engine::GameDyn) {
        let panic = LAST_PANIC.lock().ok().and_then(|mut last| last.take()).unwrap_or_else(|| "the game panicked".into());
        let saved = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let path = self.next_auto_bug_path()?;
            let path = std::path::absolute(&path).unwrap_or(path);
            let (report, encoded) = self.capture_bug_report_encoded(game, Some(panic))?;
            write_file_atomic(&path, &encoded).map(|()| (path, !report.input.is_empty()))
        }));
        let Ok(saved) = saved else {
            eprintln!("voidlith: no bug report: capturing the game after its panic panicked too");
            return;
        };
        let replays = saved.as_ref().is_ok_and(|&(_, replays)| replays);
        if let Ok(path) = self.record_bug_outcome(saved.map(|(path, _)| path)) {
            let next = if replays {
                "replaying it (`Config::bug_report`, `Engine::replay_bug_report`) panics again at the same tick"
            } else {
                "it holds the world as the panic left it and no input to replay; `Config::bugs(seconds)` keeps the seconds before a panic"
            };
            eprintln!("voidlith: read it with `voidlith inspect {}`; {next}", path.display());
        }
    }

    pub(crate) fn load_bug_report(&mut self, game: &mut dyn crate::engine::GameDyn, report: &BugReport) -> Result<(), String> {
        if !report.input.is_empty() && report.input.start_tick() != report.checkpoint.played() {
            return Err(format!(
                "bug report input starts at tick {}, but checkpoint is at played tick {}",
                report.input.start_tick(),
                report.checkpoint.played()
            ));
        }
        self.load_world(game, &report.checkpoint)?;
        #[cfg(feature = "rewind")]
        self.timeline_core.start_bug_replay(self.timeline_controls, report.input.clone());
        #[cfg(not(feature = "rewind"))]
        self.timeline_core.start_bug_replay((), report.input.clone());
        Ok(())
    }

    pub(crate) fn replay_bug_report(
        &mut self,
        game: &mut dyn crate::engine::GameDyn,
        report: &BugReport,
        #[cfg(feature = "clips")] on_clip: &mut dyn FnMut(&mut Self, f32),
    ) -> Result<u64, String> {
        self.load_bug_report(game, report)?;
        let max_steps = (report.input.len() as u64).saturating_mul(8).saturating_add(600);
        let mut steps = 0u64;
        while self.timeline_core.playing_input(self.sim.time.played()) {
            self.tick(
                game,
                #[cfg(feature = "clips")]
                on_clip,
            );
            steps += 1;
            if steps > max_steps {
                return Err(format!(
                    "bug report replay stopped at played tick {} of {}",
                    self.sim.time.played(), report.diagnostics.trigger_played
                ));
            }
        }
        Ok(self.sim.time.played())
    }

    pub(crate) fn bug_frame(&mut self, game: &dyn crate::engine::GameDyn) {
        if self.bugs.message_frames > 0 {
            self.bugs.message_frames -= 1;
        }
        if let Some(keys) = self.bugs.keys
            && self.bugs.kept > 0
            && !self.in_clip_worker()
            && self.input.frame_pressed(keys.save)
        {
            let _ = self.save_bug_report_auto(game);
        }
    }

    pub(crate) fn bug_line(&self, out: &mut crate::gfx::frame::StackStr<160>) {
        if self.bugs.message_frames > 0 {
            for c in self.bugs.message.chars() {
                if !out.push(c) {
                    break;
                }
            }
        }
    }

    pub(crate) fn drain_bug_request(&mut self, game: &dyn crate::engine::GameDyn) {
        if let Some(req) = self.bug_request.take()
            && !self.in_clip_worker()
        {
            match req {
                BugRequest::Auto => {
                    let _ = self.save_bug_report_auto(game);
                }
                BugRequest::To(path) => {
                    let _ = self.save_bug_report(game, &path);
                }
            }
        }
    }
}

impl<G: Game> Engine<G> {
    /// Keeps rolling async `WorldSave` checkpoints and trailing input covering up to `seconds`
    /// seconds for one-file `.vlbug` bug reports (`save_bug_report`, F4); `0` turns
    /// rolling bug capture off. Shares the rolling `CheckpointRing` with `keep_clips`.
    pub fn keep_bugs(&mut self, seconds: u32) {
        self.host_mut().keep_bugs(seconds);
    }

    /// How many seconds of rolling bug-report history are kept (`keep_bugs`); `0` when off.
    pub fn bugs_kept(&self) -> u32 {
        let rate = self.sim.time.tick_rate as u64;
        if rate == 0 { 0 } else { (self.bugs.kept / rate) as u32 }
    }

    /// Status line shown on the debug layer for the most recent bug report, or empty before the first.
    pub fn bug_message(&self) -> &str {
        &self.bugs.message
    }

    /// Outcome of the most recent bug report save (`save_bug_report`, `save_bug_report_auto`,
    /// hotkey, or deferred `Ctx` request).
    pub fn last_bug_report(&self) -> Option<&Result<PathBuf, String>> {
        self.bugs.last.as_ref()
    }

    /// Builds a self-contained `BugReport` at the current moment.
    pub fn capture_bug_report(&mut self) -> Result<BugReport, String> {
        let (game, mut host) = self.split_host();
        host.capture_bug_report(game)
    }

    /// Captures a `.vlbug` bug report and atomically writes it to `path`.
    /// Updates `Engine::bug_message` and `Engine::last_bug_report`.
    pub fn save_bug_report(&mut self, path: impl AsRef<Path>) -> Result<PathBuf, String> {
        let (game, mut host) = self.split_host();
        host.save_bug_report(game, path.as_ref())
    }

    /// Captures a `.vlbug` bug report into the next unused `bug-NNN.vlbug` file under `Bugs::dir`.
    pub fn save_bug_report_auto(&mut self) -> Result<PathBuf, String> {
        let (game, mut host) = self.split_host();
        host.save_bug_report_auto(game)
    }

    pub(crate) fn save_panic_report(&mut self) {
        let (game, mut host) = self.split_host();
        host.save_panic_report(game);
    }

    /// Atomically loads a `BugReport`'s embedded checkpoint via `Engine::load_world` and queues
    /// its trailing `InputLog` for playback.
    pub fn load_bug_report(&mut self, report: &BugReport) -> Result<(), String> {
        let (game, mut host) = self.split_host();
        host.load_bug_report(game, report)
    }

    /// Atomically loads a `BugReport` and synchronously runs every trailing tick up to
    /// `BugDiagnostics::trigger_played`, returning the final `Time::played` tick.
    pub fn replay_bug_report(&mut self, report: &BugReport) -> Result<u64, String> {
        #[cfg(feature = "clips")]
        {
            let init = std::sync::Arc::clone(&self.init);
            let setup = self.setup.clone();
            let (game, mut host) = self.split_host();
            host.replay_bug_report(game, report, &mut |host, secs| {
                let _ = host.save_clip_with(secs, crate::clips::worker_factory(&init, &setup));
            })
        }
        #[cfg(not(feature = "clips"))]
        {
            let (game, mut host) = self.split_host();
            host.replay_bug_report(game, report)
        }
    }
}

impl crate::engine::Ctx<'_> {
    /// Queues saving a bug report to the next `bugs/bug-NNN.vlbug` file at the end of this tick
    /// (`Engine::save_bug_report_auto`).
    pub fn save_bug_report(&mut self) {
        *self.bug_request = Some(BugRequest::Auto);
    }

    /// Queues saving a bug report to `path` at the end of this tick (`Engine::save_bug_report`).
    pub fn save_bug_report_to(&mut self, path: impl Into<PathBuf>) {
        *self.bug_request = Some(BugRequest::To(path.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::BugReport;
    use crate::engine::{Config, Ctx, Game};
    use crate::gfx::{Frame, GfxConfig};
    use crate::headless::HeadlessGame;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    #[derive(Clone)]
    struct Boss;

    impl Game for Boss {
        fn update(&mut self, ctx: &mut Ctx) {
            assert_ne!(ctx.time.tick, 400, "the boss has no arena");
        }
        fn draw(&self, _frame: &mut Frame) {}
    }

    #[test]
    fn a_panic_leaves_a_report_whose_replay_panics_at_the_same_tick() {
        let dir = std::env::temp_dir().join(format!("voidlith-panic-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = Config::new("boss").bugs(10);
        cfg.audio = false;
        cfg.gfx = GfxConfig::headless_test((64, 64));
        let mut game = HeadlessGame::new(&cfg, 1, |_| Boss).expect("headless GPU");
        game.engine.bugs.dir = dir.clone();

        assert!(catch_unwind(AssertUnwindSafe(|| game.step_ticks(500))).is_err(), "the game panics at tick 400");
        game.engine.save_panic_report();

        let report = BugReport::load(dir.join("bug-001.vlbug")).expect("the panic left a report");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(report.diagnostics.panic.as_deref(), Some("the game panicked"), "with no panic hook the text is the fallback");
        assert_eq!(report.diagnostics.trigger_played, 401, "the input runs through the tick that panicked");
        let mut fresh = HeadlessGame::new(&cfg, 1, |_| Boss).expect("headless GPU");
        assert!(catch_unwind(AssertUnwindSafe(|| fresh.engine.replay_bug_report(&report))).is_err(), "the replay panics again");
        assert_eq!(fresh.engine.sim.time.tick, 400);
    }
}
