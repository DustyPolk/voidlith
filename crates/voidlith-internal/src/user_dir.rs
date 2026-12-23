use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    Linux,
    Windows,
    MacOs,
    Web,
}

impl Platform {
    pub(crate) fn current() -> Platform {
        if cfg!(target_arch = "wasm32") {
            Platform::Web
        } else if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        }
    }
}

pub(crate) fn resolve(platform: Platform, env: impl Fn(&str) -> Option<OsString>, app: &str) -> Result<PathBuf, String> {
    let var = |name: &str| env(name).filter(|v| !v.is_empty());
    let base = match platform {
        Platform::Linux => match var("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()) {
            Some(dir) => dir,
            None => PathBuf::from(var("HOME").ok_or("no player folder: set XDG_DATA_HOME or HOME")?).join(".local/share"),
        },
        Platform::Windows => PathBuf::from(var("APPDATA").ok_or("no player folder: set APPDATA")?),
        Platform::MacOs => PathBuf::from(var("HOME").ok_or("no player folder: set HOME")?).join("Library/Application Support"),
        Platform::Web => return Err("a browser keeps player files in localStorage, not in a folder".into()),
    };
    Ok(base.join(app))
}

/// The player's folder for `app` on the running system.
pub fn user_dir(app: &str) -> Result<PathBuf, String> {
    resolve(Platform::current(), |name| std::env::var_os(name), app)
}

/// What Windows forbids in a file name is turned into `_`.
#[cfg_attr(not(any(target_arch = "wasm32", feature = "winit-wayland", feature = "winit-x11", feature = "winit-wayland-csd")), allow(dead_code))]
pub(crate) fn app_folder_name(title: &str, app_id: Option<&str>) -> String {
    let raw = app_id.filter(|id| !id.trim().is_empty()).unwrap_or(title);
    let clean: String = raw.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let trimmed = clean.trim_matches(|c| c == '.' || c == ' ');
    let stem = trimmed.split('.').next().unwrap_or("").to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || ["COM", "LPT"].iter().any(|p| stem.strip_prefix(p).is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")));
    match trimmed {
        "" => "voidlith-game".into(),
        _ if device => format!("_{trimmed}"),
        _ => trimmed.into(),
    }
}

/// The player's files: read, written and removed by name, in the player's folder on a
/// desktop and in `localStorage` in a browser. A game with no folder (a headless game, or
/// a desktop whose folder could not be found) reads nothing and cannot write.
pub struct UserFiles {
    dir: Option<PathBuf>,
    #[cfg(target_arch = "wasm32")]
    app: String,
    replay: Replay,
}

type FirstContents = HashMap<String, Option<Vec<u8>>>;

enum Replay {
    Off,
    Record(Mutex<FirstContents>),
    #[cfg_attr(not(feature = "clips"), allow(dead_code))]
    Play(Mutex<HashMap<String, Vec<u8>>>),
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl UserFiles {
    pub(crate) fn new(cfg: &crate::engine::Config) -> UserFiles {
        UserFiles {
            dir: cfg.user_dir.clone(),
            #[cfg(target_arch = "wasm32")]
            app: app_folder_name(&cfg.title, cfg.app_id.as_deref()),
            replay: if cfg!(all(feature = "clips", not(target_arch = "wasm32"))) { Replay::Record(Mutex::default()) } else { Replay::Off },
        }
    }

    #[cfg(feature = "clips")]
    pub(crate) fn for_clip(&self) -> UserFiles {
        let files = match &self.replay {
            Replay::Off => HashMap::new(),
            Replay::Record(first) => lock(first).iter().filter_map(|(name, bytes)| Some((name.clone(), bytes.clone()?))).collect(),
            Replay::Play(files) => lock(files).clone(),
        };
        UserFiles {
            dir: self.dir.clone(),
            #[cfg(target_arch = "wasm32")]
            app: self.app.clone(),
            replay: Replay::Play(Mutex::new(files)),
        }
    }

    fn note_first(&self, name: &str, bytes: impl FnOnce() -> Option<Vec<u8>>) {
        if let Replay::Record(first) = &self.replay {
            lock(first).entry(name.to_string()).or_insert_with(bytes);
        }
    }

    fn played(&self) -> Option<MutexGuard<'_, HashMap<String, Vec<u8>>>> {
        match &self.replay {
            Replay::Play(files) => Some(lock(files)),
            _ => None,
        }
    }

    /// The folder the files live in, when there is one.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Whether this `UserFiles` has backing storage (a desktop `user_dir`, a clip-replay
    /// in-memory snapshot, or browser `localStorage`). False for default headless tests where
    /// `Config::user_dir` is `None`, avoiding all filesystem calls at boot (Rule R9).
    pub(crate) fn has_storage(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            true
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.dir.is_some() || matches!(self.replay, Replay::Play(_))
        }
    }

    /// The file's bytes, or `None` when it does not exist.
    pub fn read(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        check_name(name)?;
        if let Some(files) = self.played() {
            return Ok(files.get(name).cloned());
        }
        let read = self.read_checked(name);
        if let Ok(bytes) = &read {
            self.note_first(name, || bytes.clone());
        }
        read
    }

    /// Writes the file whole or not at all, making the player's folder on the first write.
    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        check_name(name)?;
        if let Some(mut files) = self.played() {
            files.insert(name.to_string(), bytes.to_vec());
            return Ok(());
        }
        self.note_first(name, || self.read_checked(name).ok().flatten());
        self.write_checked(name, bytes)
    }

    /// Removes the file. A file that is not there is not an error.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        check_name(name)?;
        if let Some(mut files) = self.played() {
            files.remove(name);
            return Ok(());
        }
        self.note_first(name, || self.read_checked(name).ok().flatten());
        self.remove_checked(name)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn read_checked(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(dir) = &self.dir else { return Ok(None) };
        let path = dir.join(name);
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn write_checked(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let dir = self.dir.as_ref().ok_or("this game has no player folder to write to")?;
        let path = dir.join(name);
        let mut tmp = path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let fail = |e: std::io::Error| format!("{}: {e}", path.display());
        std::fs::create_dir_all(path.parent().unwrap_or(dir)).map_err(fail)?;
        let written = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &path));
        written.map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            fail(e)
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn remove_checked(&self, name: &str) -> Result<(), String> {
        let Some(dir) = &self.dir else { return Ok(()) };
        let path = dir.join(name);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn storage() -> Result<web_sys::Storage, String> {
        web_sys::window().ok_or("no window")?.local_storage().map_err(|e| format!("localStorage: {e:?}"))?.ok_or_else(|| "localStorage is not available".to_string())
    }

    #[cfg(target_arch = "wasm32")]
    fn key(&self, name: &str) -> String {
        format!("{}/{name}", self.app)
    }

    #[cfg(target_arch = "wasm32")]
    fn read_checked(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let key = self.key(name);
        match Self::storage()?.get_item(&key).map_err(|e| format!("{key}: {e:?}"))? {
            Some(text) => base64_decode(&text).map(Some).map_err(|e| format!("{key}: {e}")),
            None => Ok(None),
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn write_checked(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let key = self.key(name);
        Self::storage()?.set_item(&key, &base64_encode(bytes)).map_err(|e| format!("{key}: the browser refused the write (it keeps about 5 MB for a site): {e:?}"))
    }

    #[cfg(target_arch = "wasm32")]
    fn remove_checked(&self, name: &str) -> Result<(), String> {
        let key = self.key(name);
        Self::storage()?.remove_item(&key).map_err(|e| format!("{key}: {e:?}"))
    }
}

fn check_name(name: &str) -> Result<(), String> {
    let plain = !name.is_empty() && name.split('/').all(|part| !part.is_empty() && part != "." && part != ".." && !part.contains(['\\', ':', '\0']));
    if plain { Ok(()) } else { Err(format!("{name:?} is not a file name in the player's folder: use names like \"settings.json\" or \"saves/slot1.sav\"")) }
}

#[cfg(any(target_arch = "wasm32", test))]
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

#[cfg(any(target_arch = "wasm32", test))]
const B64_VALUE: [u8; 256] = {
    let mut table = [u8::MAX; 256];
    let mut i = 0;
    while i < 64 {
        table[B64[i] as usize] = i as u8;
        i += 1;
    }
    table
};

#[cfg(any(target_arch = "wasm32", test))]
fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(any(target_arch = "wasm32", test))]
fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let bad = || "the stored text is not base64".to_string();
    if text.len() % 4 != 0 {
        return Err(bad());
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    for quad in text.as_bytes().chunks(4) {
        let pad = quad.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 {
            return Err(bad());
        }
        let mut n = 0u32;
        for &c in &quad[..4 - pad] {
            let value = B64_VALUE[c as usize];
            if value == u8::MAX {
                return Err(bad());
            }
            n = n << 6 | value as u32;
        }
        n <<= 6 * pad as u32;
        out.extend_from_slice(&n.to_be_bytes()[1..4 - pad]);
    }
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(any(target_arch = "wasm32", feature = "winit-wayland", feature = "winit-x11", feature = "winit-wayland-csd")), allow(dead_code))]
pub(crate) fn is_source_folder(dir: &Path) -> bool {
    dir.join("assets").is_dir() && dir.join("Cargo.toml").is_file()
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(any(target_arch = "wasm32", feature = "winit-wayland", feature = "winit-x11", feature = "winit-wayland-csd")), allow(dead_code))]
pub(crate) fn fill_user_dir(cfg: &mut crate::engine::Config) {
    if cfg.user_dir.is_some() {
        return;
    }
    match user_dir(&app_folder_name(&cfg.title, cfg.app_id.as_deref())) {
        Ok(dir) => cfg.user_dir = Some(dir),
        Err(why) => eprintln!("voidlith: {why}; player files stay in memory"),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(any(target_arch = "wasm32", feature = "winit-wayland", feature = "winit-x11", feature = "winit-wayland-csd")), allow(dead_code))]
pub(crate) fn rebase_default_dirs(cfg: &mut crate::engine::Config) {
    let Some(base) = cfg.user_dir.clone() else { return };
    let rebase = |dir: &mut PathBuf| {
        if dir.is_relative() {
            *dir = base.join(&*dir);
        }
    };
    #[cfg(feature = "bugs")]
    rebase(&mut cfg.bug_dir);
    #[cfg(feature = "clips")]
    rebase(&mut cfg.clip_dir);
    #[cfg(not(any(feature = "bugs", feature = "clips")))]
    let _ = rebase;
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(any(target_arch = "wasm32", feature = "winit-wayland", feature = "winit-x11", feature = "winit-wayland-csd")), allow(dead_code))]
pub(crate) fn no_player_folder_reason(cfg: &crate::engine::Config, in_source_folder: bool) -> Option<String> {
    (cfg.user_dir.is_none() && !in_source_folder).then(|| "this game has no player folder, so what it would save beside the game is not saved".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| OsString::from(*v))
    }

    #[test]
    fn linux_takes_xdg_data_home_then_home() {
        assert_eq!(resolve(Platform::Linux, env(&[("XDG_DATA_HOME", "/x"), ("HOME", "/h")]), "g").unwrap(), PathBuf::from("/x/g"));
        assert_eq!(resolve(Platform::Linux, env(&[("HOME", "/h")]), "g").unwrap(), PathBuf::from("/h/.local/share/g"));
        assert_eq!(resolve(Platform::Linux, env(&[("XDG_DATA_HOME", ""), ("HOME", "/h")]), "g").unwrap(), PathBuf::from("/h/.local/share/g"));
    }

    #[test]
    fn a_relative_xdg_data_home_is_ignored() {
        assert_eq!(resolve(Platform::Linux, env(&[("XDG_DATA_HOME", "relative/dir"), ("HOME", "/h")]), "g").unwrap(), PathBuf::from("/h/.local/share/g"));
    }

    #[test]
    fn windows_takes_appdata() {
        assert_eq!(resolve(Platform::Windows, env(&[("APPDATA", "C:/Users/p/AppData/Roaming")]), "g").unwrap(), PathBuf::from("C:/Users/p/AppData/Roaming/g"));
    }

    #[test]
    fn macos_takes_application_support() {
        assert_eq!(resolve(Platform::MacOs, env(&[("HOME", "/Users/p")]), "g").unwrap(), PathBuf::from("/Users/p/Library/Application Support/g"));
    }

    #[test]
    fn no_home_is_an_error_that_names_the_variable() {
        let linux = resolve(Platform::Linux, env(&[]), "g").unwrap_err();
        assert!(linux.contains("XDG_DATA_HOME") && linux.contains("HOME"), "{linux}");
        assert!(resolve(Platform::Windows, env(&[]), "g").unwrap_err().contains("APPDATA"));
        assert!(resolve(Platform::MacOs, env(&[]), "g").unwrap_err().contains("HOME"));
        assert!(resolve(Platform::Web, env(&[("HOME", "/h")]), "g").is_err());
    }

    #[test]
    fn folder_names_lose_what_windows_forbids() {
        assert_eq!(app_folder_name("My: Game?", None), "My_ Game_");
        assert_eq!(app_folder_name("a/b\\c|d\u{7}", None), "a_b_c_d_");
        assert_eq!(app_folder_name("  ..Game.. ", None), "Game");
        assert_eq!(app_folder_name("...", None), "voidlith-game");
        assert_eq!(app_folder_name("Title", Some("com.example.files")), "com.example.files");
        assert_eq!(app_folder_name("Title", Some(" ")), "Title");
        assert_eq!(app_folder_name("con", None), "_con");
        assert_eq!(app_folder_name("Lpt3.txt", None), "_Lpt3.txt");
        assert_eq!(app_folder_name("Console", None), "Console");
    }

    #[test]
    fn file_names_cannot_leave_the_folder() {
        for bad in ["", "..", "../x", "/abs", "a//b", "a/./b", "c:x", "a\\b"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        for good in ["settings.json", "saves/slot1.sav"] {
            assert!(check_name(good).is_ok(), "{good:?}");
        }
    }

    #[test]
    fn base64_round_trips_every_length() {
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
        assert_eq!(base64_encode(b"M"), "TQ==");
        for len in 0..40usize {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(base64_decode(&base64_encode(&bytes)).unwrap(), bytes);
        }
        let alphabet = std::str::from_utf8(B64).unwrap();
        let every_byte: Vec<u8> = (0..=255).collect();
        assert_eq!(base64_decode(&base64_encode(&every_byte)).unwrap(), every_byte);
        for quad in alphabet.as_bytes().chunks(4) {
            let quad = std::str::from_utf8(quad).unwrap();
            assert_eq!(base64_encode(&base64_decode(quad).unwrap()), quad);
        }
        assert_eq!(base64_decode("TWE=").unwrap(), b"Ma");
        assert_eq!(base64_decode("TQ==").unwrap(), b"M");
        assert!(base64_decode("T=E=").is_err());
        assert!(base64_decode("TW\u{e9}u").is_err());
        assert!(base64_decode("abc").is_err());
        assert!(base64_decode("ab!d").is_err());
    }

    #[test]
    fn a_source_folder_needs_assets_and_a_manifest() {
        let dir = std::env::temp_dir().join(format!("voidlith-user-dir-source-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        assert!(!is_source_folder(&dir));
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        assert!(is_source_folder(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_packaged_game_reads_its_default_folders_against_the_player_folder() {
        let mut cfg = crate::engine::Config::new("Game");
        cfg.user_dir = Some("/p/Game".into());
        rebase_default_dirs(&mut cfg);
        #[cfg(feature = "bugs")]
        assert_eq!(cfg.bug_dir, PathBuf::from("/p/Game/bugs"));
        #[cfg(feature = "clips")]
        assert_eq!(cfg.clip_dir, PathBuf::from("/p/Game/clips"));

        let mut cfg = crate::engine::Config::new("Game");
        cfg.user_dir = Some("/p/Game".into());
        #[cfg(feature = "bugs")]
        {
            cfg.bug_dir = "/elsewhere".into();
            rebase_default_dirs(&mut cfg);
            assert_eq!(cfg.bug_dir, PathBuf::from("/elsewhere"));
        }
    }

    #[cfg(feature = "clips")]
    #[test]
    fn a_clip_sees_each_file_as_it_was_before_the_game_first_touched_it_and_writes_none() {
        let dir = std::env::temp_dir().join(format!("voidlith-user-dir-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.txt"), "old").unwrap();
        let mut cfg = crate::engine::Config::new("Game");
        cfg.user_dir = Some(dir.clone());
        let live = UserFiles::new(&cfg);
        live.write("old.txt", b"new").unwrap();
        live.write("made.txt", b"made").unwrap();

        let clip = live.for_clip();
        assert_eq!(clip.dir(), Some(dir.as_path()));
        assert_eq!(clip.read("old.txt"), Ok(Some(b"old".to_vec())));
        assert_eq!(clip.read("made.txt"), Ok(None));
        clip.write("old.txt", b"clip").unwrap();
        clip.remove("made.txt").unwrap();
        assert_eq!(clip.read("old.txt"), Ok(Some(b"clip".to_vec())));
        assert_eq!(std::fs::read(dir.join("old.txt")).unwrap(), b"new");
        assert_eq!(std::fs::read(dir.join("made.txt")).unwrap(), b"made");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_packaged_game_with_no_player_folder_has_a_reason_to_refuse_its_default_folders() {
        let cfg = crate::engine::Config::new("Game");
        assert!(no_player_folder_reason(&cfg, false).is_some_and(|why| why.contains("no player folder")));
        assert_eq!(no_player_folder_reason(&cfg, true), None);
        let mut cfg = cfg;
        cfg.user_dir = Some("/p/Game".into());
        assert_eq!(no_player_folder_reason(&cfg, false), None);
    }
}
