//! Unified file watching and hot reload coordination (SPEC.md sections 10.4, 18.4, 14.7, 17.6).
//!
//! Coordinates art, Tiled maps, custom/engine shaders, Luau scripts, and tuning files from one
//! display-frame clock (`Engine::advance`) using uniform `(mtime, len)` file stamps and a single
//! `enabled` switch (zero filesystem calls and zero allocations when disabled, Rules R4/R9).

use crate::assets::Assets;
use crate::gfx::Renderer;
#[cfg(feature = "lua")]
use crate::script::Scripts;
use crate::sim_state::WorldSlot;
use crate::tuning::Tuning;
pub(crate) use voidlith_sim::stamp::{Stamp, refresh_stamps, watch_files};
#[cfg(feature = "lua")]
pub(crate) use voidlith_sim::stamp::stamp;

/// Displayed frames between two automatic file checks (~twice a second at 60 fps).
pub const POLL_INTERVAL_FRAMES: u32 = 30;

enum Trigger {
    Poll,
    StartOnFirstEnabledFrame,
    Watching(notices::Notices),
}

impl Trigger {
    fn default_for_build() -> Trigger {
        if notices::BUILT { Trigger::StartOnFirstEnabledFrame } else { Trigger::Poll }
    }
}

/// The engine subsystems polled by [`HotReload`].
pub(crate) struct ReloadTargets<'a> {
    pub assets: &'a mut Assets,
    pub gfx: &'a mut Renderer,
    pub world: &'a mut WorldSlot,
    pub tuning: &'a mut Tuning,
    pub weather_on: bool,
    #[cfg(feature = "lua")]
    pub scripts: &'a mut Scripts,
}

/// Coordinates hot reloading across all watched engine subsystems.
pub struct HotReload {
    /// Whether automatic file watching is active. Defaults to `cfg!(debug_assertions)`.
    /// When `false`, polling performs zero filesystem calls and zero allocations.
    pub enabled: bool,
    frames: u64,
    interval: u32,
    trigger: Trigger,
}

impl Default for HotReload {
    fn default() -> Self {
        Self::new()
    }
}

impl HotReload {
    pub fn new() -> Self {
        Self {
            enabled: cfg!(debug_assertions),
            frames: 0,
            interval: POLL_INTERVAL_FRAMES,
            trigger: Trigger::default_for_build(),
        }
    }

    /// Whether a save is seen through the system's file notices on the next frame (the default
    /// with the `hot-reload-notices` feature, except on the web) or only by the look every
    /// `interval` frames, which runs either way.
    pub fn set_notices(&mut self, on: bool) {
        self.trigger = if on { Trigger::default_for_build() } else { Trigger::Poll };
    }

    /// Whether the system's file notices are being watched now. `false` until the first frame
    /// with `enabled` on, and when the watcher could not start.
    pub fn watching(&self) -> bool {
        matches!(self.trigger, Trigger::Watching(_))
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn interval(&self) -> u32 {
        self.interval
    }

    pub fn set_interval(&mut self, frames: u32) {
        self.interval = frames.max(1);
    }

    /// Advances the display-frame clock and returns `true` when an automatic poll is due.
    /// Returns `false` immediately with zero work when `enabled` is `false`.
    pub(crate) fn poll_due(&mut self) -> bool {
        if !self.enabled {
            return false;
        }
        let due = self.frames.is_multiple_of(self.interval as u64);
        self.frames += 1;
        match &self.trigger {
            Trigger::Poll => due,
            Trigger::Watching(notices) => notices.take() | due,
            Trigger::StartOnFirstEnabledFrame => {
                self.trigger = notices::Notices::start(self.interval).map_or(Trigger::Poll, Trigger::Watching);
                true
            }
        }
    }

    /// Runs `f` only when `enabled` is `true` and the frame interval is due.
    #[cfg(test)]
    fn poll_with<T: Default>(&mut self, f: impl FnOnce() -> T) -> T {
        if !self.poll_due() {
            return T::default();
        }
        f()
    }

    /// Checks watched assets, shaders, maps, scripts, and the tuning file when enabled and due.
    /// Returns the number of reloads that succeeded. Zero syscalls and zero allocations when off.
    pub(crate) fn poll(&mut self, targets: ReloadTargets<'_>) -> usize {
        if !self.poll_due() {
            return 0;
        }
        self.reload_now(targets)
    }

    /// Checks every watched subsystem immediately, regardless of the frame interval.
    pub(crate) fn reload_now(&mut self, targets: ReloadTargets<'_>) -> usize {
        let mut trigger = std::mem::replace(&mut self.trigger, Trigger::Poll);
        let reloaded = match &mut trigger {
            Trigger::Watching(notices) => notices.look_and_watch_new_folders(self.interval, || self.look(targets)),
            _ => self.look(targets),
        };
        self.trigger = trigger;
        reloaded
    }

    fn look(&mut self, targets: ReloadTargets<'_>) -> usize {
        let mut reloaded = targets.assets.reload_changed(targets.gfx, targets.world);
        #[cfg(feature = "lua")]
        {
            reloaded += targets.scripts.reload_changed();
        }
        if targets.tuning.reload_file(targets.gfx, targets.weather_on) {
            reloaded += 1;
        }
        reloaded
    }

    #[cfg(feature = "lua")]
    #[cfg_attr(not(feature = "rewind"), allow(dead_code))]
    pub(crate) fn reload_scripts_if_enabled(&self, scripts: &mut Scripts) -> usize {
        if !self.enabled {
            return 0;
        }
        scripts.reload_changed()
    }
}

#[cfg(all(feature = "hot-reload-notices", not(target_arch = "wasm32")))]
mod notices {
    use notify::{Config, Event, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    pub(super) const BUILT: bool = true;

    /// inotify sends a notice when a file written to is closed, so a file is read once it is
    /// whole; the notices of its creation and each write before that are not asked for.
    const KINDS: EventKindMask = if cfg!(target_os = "linux") {
        EventKindMask::REMOVE.union(EventKindMask::MODIFY_NAME).union(EventKindMask::MODIFY_META).union(EventKindMask::ACCESS_CLOSE)
    } else {
        EventKindMask::CORE
    };

    pub(super) struct Notices {
        watcher: RecommendedWatcher,
        look_requested: Arc<AtomicBool>,
        folders: Vec<PathBuf>,
    }

    impl Notices {
        pub(super) fn start(interval: u32) -> Option<Notices> {
            let look_requested = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&look_requested);
            let on_notice = move |_: notify::Result<Event>| flag.store(true, Ordering::Relaxed);
            match RecommendedWatcher::new(on_notice, Config::default().with_event_kinds(KINDS)) {
                Ok(watcher) => Some(Notices { watcher, look_requested, folders: Vec::new() }),
                Err(e) => {
                    eprintln!("voidlith: hot reload cannot watch for file notices ({e}); it looks every {interval} frames");
                    None
                }
            }
        }

        pub(super) fn take(&self) -> bool {
            self.look_requested.swap(false, Ordering::Relaxed)
        }

        pub(super) fn look_and_watch_new_folders<T>(&mut self, interval: u32, look: impl FnOnce() -> T) -> T {
            let seen = self.folders.len();
            let out = voidlith_sim::stamp::note_folders(&mut self.folders, look);
            for folder in &self.folders[seen..] {
                if let Err(e) = self.watcher.watch(folder, RecursiveMode::NonRecursive) {
                    eprintln!("voidlith: hot reload cannot watch {} ({e}); its files are looked at every {} frames", folder.display(), interval);
                }
            }
            out
        }
    }
}

#[cfg(not(all(feature = "hot-reload-notices", not(target_arch = "wasm32"))))]
mod notices {
    pub(super) const BUILT: bool = false;

    pub(super) enum Notices {}

    impl Notices {
        pub(super) fn start(_interval: u32) -> Option<Notices> {
            None
        }

        pub(super) fn take(&self) -> bool {
            match *self {}
        }

        pub(super) fn look_and_watch_new_folders<T>(&mut self, _interval: u32, _look: impl FnOnce() -> T) -> T {
            match *self {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let d = std::env::temp_dir().join(format!("voidlith-hot-reload-{tag}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn stamp_detects_same_mtime_length_change_and_creation_or_deletion() {
        let dir = TempDir::new("stamp");
        let path = dir.0.join("script.luau");
        let mut watched = watch_files([path.clone()]);
        assert_eq!(watched[0].1, None, "missing file stamps as None");
        assert!(!refresh_stamps(&mut watched));

        // File created.
        std::fs::write(&path, "return 1").unwrap();
        let orig_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert!(refresh_stamps(&mut watched), "creation is detected");
        assert!(!refresh_stamps(&mut watched), "steady file does not re-trigger");

        // Rewrite with different length while forcing the exact same mtime.
        std::fs::write(&path, "return 123456").unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(orig_mtime).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), orig_mtime);
        assert!(refresh_stamps(&mut watched), "same-mtime length change is detected by (mtime, len) stamp");
        assert!(!refresh_stamps(&mut watched));

        // File deleted.
        std::fs::remove_file(&path).unwrap();
        assert!(refresh_stamps(&mut watched), "deletion is detected");
        assert_eq!(watched[0].1, None);
    }

    #[test]
    fn disabled_hot_reload_never_polls_and_does_not_allocate() {
        let mut hr = HotReload::new();
        hr.set_enabled(false);
        let mut polls = 0usize;
        let before = crate::test_alloc::alloc_count();
        for _ in 0..120 {
            hr.poll_with(|| polls += 1);
        }
        let after = crate::test_alloc::alloc_count();
        assert_eq!(polls, 0, "disabled HotReload must never trigger a poll");
        assert_eq!(after - before, 0, "disabled HotReload must never allocate");
    }

    #[test]
    fn poll_due_does_nothing_when_disabled_under_notices() {
        let mut hr = HotReload::new();
        hr.set_notices(true);
        hr.set_enabled(false);
        let before = crate::test_alloc::alloc_count();
        let due = (0..120).filter(|_| hr.poll_due()).count();
        let after = crate::test_alloc::alloc_count();
        assert_eq!(due, 0);
        assert_eq!(after - before, 0, "disabled HotReload must never allocate under notices");
        assert!(!hr.watching(), "no watcher starts while hot reload is off");

        hr.set_enabled(true);
        assert!(hr.poll_due(), "the first frame on looks, to learn the folders to watch");
        assert_eq!(hr.watching(), cfg!(all(feature = "hot-reload-notices", not(target_arch = "wasm32"))));
        hr.set_enabled(false);
        assert_eq!((0..120).filter(|_| hr.poll_due()).count(), 0, "a running watcher starts no look while hot reload is off");
    }

    #[test]
    fn poll_due_with_no_change_costs_under_half_a_microsecond() {
        for notices in [false, true] {
            let mut hr = HotReload::new();
            hr.set_notices(notices);
            hr.set_enabled(true);
            hr.poll_due();
            let best = (0..5)
                .map(|_| {
                    let t = std::time::Instant::now();
                    for _ in 0..100_000 {
                        std::hint::black_box(hr.poll_due());
                    }
                    t.elapsed()
                })
                .min()
                .unwrap();
            let micros = best.as_secs_f64() * 1e6 / 100_000.0;
            eprintln!("poll_due with no change, notices {notices} (watching {}): {micros:.4} us a frame, best of 5 runs of 100,000", hr.watching());
            assert!(micros < 0.5, "poll_due took {micros} us a frame");
        }
    }

    #[test]
    fn enabled_hot_reload_polls_on_interval_boundaries() {
        let mut hr = HotReload::new();
        hr.set_notices(false);
        hr.set_enabled(true);
        hr.set_interval(30);
        let mut fired_at = Vec::new();
        for frame in 0..65 {
            if hr.poll_with(|| true) {
                fired_at.push(frame);
            }
        }
        assert_eq!(fired_at, vec![0, 30, 60]);
    }
}
