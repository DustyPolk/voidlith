//! **Player Prefs** (ADR-0015): player-owned local preferences persisted in the player's
//! data folder (`user_dir`), strictly separate from author `Settings` and **World Save**.
//!
//! Pure-CPU, zero-dependency JSON persistence so every build preset (including ultra-lean
//! builds without `serde_json`) shares the same lossless data model:
//! - Audio bus volumes (`master`, `music`, `effects`, `interface`), clamped to `0.0..=1.0`.
//! - Window preferences (`mode`, `vsync`).
//! - Active language code (`Option<String>`).
//! - Presentation-only comfort overrides (`reduce_flashes`, `shake_scale` clamped to
//!   `0.0..=1.0`); simulation-altering toggles such as skipping hit-stop are excluded per
//!   ADR-0015.
//! - Rebound control bindings slot (`BTreeMap<String, Vec<Button>>`).
//! - Game-owned JSON extension object (`game: PrefsObject`).
//! - Lossless preservation of unknown top-level JSON keys across load/save cycles.

use crate::input::Button;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// File name for **Player Prefs** inside the player's folder (`UserFiles`).
pub const PREFS_FILE: &str = "prefs.json";

/// Backup sibling file name written when `prefs.json` cannot be parsed or read cleanly.
pub const PREFS_BAD_FILE: &str = "prefs.json.bad";

/// Maximum JSON nesting depth accepted when parsing `prefs.json`.
const MAX_JSON_DEPTH: usize = 64;

/// How the window sits on the screen (SPEC 3.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WindowMode {
    /// A window of the configured size.
    #[default]
    Windowed,
    /// The window covers its whole monitor with no border. The monitor's video mode stays as it is.
    Fullscreen,
}

impl WindowMode {
    /// Toggles between `Windowed` and `Fullscreen`.
    pub fn other(self) -> WindowMode {
        match self {
            WindowMode::Windowed => WindowMode::Fullscreen,
            WindowMode::Fullscreen => WindowMode::Windowed,
        }
    }

    /// Canonical lowercase JSON string for this mode (`"windowed"` or `"fullscreen"`).
    pub fn as_str(self) -> &'static str {
        match self {
            WindowMode::Windowed => "windowed",
            WindowMode::Fullscreen => "fullscreen",
        }
    }

    /// Parses `"windowed"` or `"fullscreen"` (ASCII case-insensitive).
    pub fn from_name(s: &str) -> Option<WindowMode> {
        if s.eq_ignore_ascii_case("windowed") {
            Some(WindowMode::Windowed)
        } else if s.eq_ignore_ascii_case("fullscreen") {
            Some(WindowMode::Fullscreen)
        } else {
            None
        }
    }
}

/// Player audio bus volumes (`0.0..=1.0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioPrefs {
    pub master: f32,
    pub music: f32,
    pub effects: f32,
    pub interface: f32,
}

impl Default for AudioPrefs {
    fn default() -> Self {
        Self { master: 1.0, music: 1.0, effects: 1.0, interface: 1.0 }
    }
}

/// Player window preferences (`mode` and `vsync`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowPrefs {
    pub mode: WindowMode,
    pub vsync: bool,
}

impl Default for WindowPrefs {
    fn default() -> Self {
        Self { mode: WindowMode::Windowed, vsync: true }
    }
}

/// Presentation-only comfort overrides (ADR-0015).
///
/// Applied strictly at presentation/render time without altering simulation ticks or
/// `SimState::state_hash()`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComfortPrefs {
    /// Reduces flashes, suppresses lightning impact frames and return strokes, attenuates
    /// flash lights, and caps/blends fast colour cycling. Evaluates as
    /// `author_settings.reduce_flashes || player_prefs.comfort.reduce_flashes`.
    pub reduce_flashes: bool,
    /// Multiplier for camera shake at render/view time, clamped to `0.0..=1.0`.
    pub shake_scale: f32,
}

impl Default for ComfortPrefs {
    fn default() -> Self {
        Self { reduce_flashes: false, shake_scale: 1.0 }
    }
}

/// Clamps a unit-range preference (`shake_scale`, bus volume) to `0.0..=1.0`, falling back to
/// `1.0` when `value` is `NaN` or infinite.
#[inline]
pub fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() { value.clamp(0.0, 1.0) } else { 1.0 }
}

/// A JSON value stored in a **Player Prefs** game extension object or preserved unknown field.
#[derive(Clone, Debug, PartialEq)]
pub enum PrefsValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Array(Vec<PrefsValue>),
    Object(PrefsObject),
}

impl PrefsValue {
    pub fn is_null(&self) -> bool {
        matches!(self, PrefsValue::Null)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match *self {
            PrefsValue::Bool(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            PrefsValue::Int(n) => Some(n),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            PrefsValue::Int(n) => Some(n as f64),
            PrefsValue::Float(f) => Some(f),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            PrefsValue::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[PrefsValue]> {
        match self {
            PrefsValue::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&PrefsObject> {
        match self {
            PrefsValue::Object(o) => Some(o),
            _ => None,
        }
    }

    pub fn as_object_mut(&mut self) -> Option<&mut PrefsObject> {
        match self {
            PrefsValue::Object(o) => Some(o),
            _ => None,
        }
    }
}

impl From<bool> for PrefsValue {
    fn from(v: bool) -> Self {
        PrefsValue::Bool(v)
    }
}

impl From<i64> for PrefsValue {
    fn from(v: i64) -> Self {
        PrefsValue::Int(v)
    }
}

impl From<i32> for PrefsValue {
    fn from(v: i32) -> Self {
        PrefsValue::Int(i64::from(v))
    }
}

impl From<u32> for PrefsValue {
    fn from(v: u32) -> Self {
        PrefsValue::Int(i64::from(v))
    }
}

impl From<f64> for PrefsValue {
    fn from(v: f64) -> Self {
        if v.is_finite() { PrefsValue::Float(v) } else { PrefsValue::Null }
    }
}

impl From<f32> for PrefsValue {
    fn from(v: f32) -> Self {
        if v.is_finite() { PrefsValue::Float(f64::from(v)) } else { PrefsValue::Null }
    }
}

impl From<String> for PrefsValue {
    fn from(v: String) -> Self {
        PrefsValue::String(v)
    }
}

impl From<&str> for PrefsValue {
    fn from(v: &str) -> Self {
        PrefsValue::String(v.to_owned())
    }
}

impl From<Vec<PrefsValue>> for PrefsValue {
    fn from(v: Vec<PrefsValue>) -> Self {
        PrefsValue::Array(v)
    }
}

impl From<PrefsObject> for PrefsValue {
    fn from(v: PrefsObject) -> Self {
        PrefsValue::Object(v)
    }
}

/// Order-preserving JSON object for game-defined preferences and unknown top-level fields.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrefsObject {
    entries: Vec<(String, PrefsValue)>,
}

impl PrefsObject {
    pub fn new() -> Self {
        Self { entries: Vec::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &PrefsValue)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn get(&self, key: &str) -> Option<&PrefsValue> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut PrefsValue> {
        self.entries.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn get_bool(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(PrefsValue::as_bool)
    }

    pub fn get_i64(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(PrefsValue::as_i64)
    }

    pub fn get_f64(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(PrefsValue::as_f64)
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(PrefsValue::as_str)
    }

    pub fn get_array(&self, key: &str) -> Option<&[PrefsValue]> {
        self.get(key).and_then(PrefsValue::as_array)
    }

    pub fn get_object(&self, key: &str) -> Option<&PrefsObject> {
        self.get(key).and_then(PrefsValue::as_object)
    }

    /// Inserts or replaces `key` while preserving existing key order.
    pub fn set(&mut self, key: impl Into<String>, value: impl Into<PrefsValue>) {
        let key = key.into();
        let value = value.into();
        if let Some((_, slot)) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            *slot = value;
        } else {
            self.entries.push((key, value));
        }
    }

    /// Removes `key` if present, returning its previous value.
    pub fn remove(&mut self, key: &str) -> Option<PrefsValue> {
        let idx = self.entries.iter().position(|(k, _)| k == key)?;
        Some(self.entries.remove(idx).1)
    }
}

/// Player-owned preferences persisted outside **World Save** (ADR-0015).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerPrefs {
    audio: AudioPrefs,
    window: WindowPrefs,
    language: Option<String>,
    comfort: ComfortPrefs,
    bindings: BTreeMap<String, Vec<Button>>,
    game: PrefsObject,
    unknown: PrefsObject,
}

/// Outcome of loading **Player Prefs** from persisted bytes.
#[derive(Clone, Debug, PartialEq)]
pub enum PrefsLoadOutcome {
    /// No `prefs.json` existed yet; initialized from defaults.
    Default(PlayerPrefs),
    /// Existing `prefs.json` parsed cleanly.
    Loaded(PlayerPrefs),
    /// Existing `prefs.json` was corrupt or unreadable; callers should write `backup_bytes`
    /// to [`PREFS_BAD_FILE`] and report `diagnostic` once while continuing with `prefs`.
    Recovered {
        prefs: PlayerPrefs,
        backup_bytes: Vec<u8>,
        diagnostic: String,
    },
}

impl PrefsLoadOutcome {
    pub fn prefs(&self) -> &PlayerPrefs {
        match self {
            PrefsLoadOutcome::Default(p) | PrefsLoadOutcome::Loaded(p) | PrefsLoadOutcome::Recovered { prefs: p, .. } => p,
        }
    }

    pub fn into_prefs(self) -> PlayerPrefs {
        match self {
            PrefsLoadOutcome::Default(p) | PrefsLoadOutcome::Loaded(p) | PrefsLoadOutcome::Recovered { prefs: p, .. } => p,
        }
    }

    pub fn diagnostic(&self) -> Option<&str> {
        match self {
            PrefsLoadOutcome::Recovered { diagnostic, .. } => Some(diagnostic.as_str()),
            _ => None,
        }
    }
}

impl PlayerPrefs {
    /// Creates default **Player Prefs** seeded with the game's configured window defaults.
    pub fn with_window_defaults(window: WindowPrefs) -> Self {
        Self { window, ..Self::default() }
    }

    /// Loads **Player Prefs** from optional file bytes, recovering cleanly on invalid UTF-8 or
    /// malformed JSON by returning defaults, the exact raw backup bytes, and one diagnostic.
    pub fn load_bytes(bytes: Option<&[u8]>, window_defaults: WindowPrefs) -> PrefsLoadOutcome {
        let Some(raw) = bytes else {
            return PrefsLoadOutcome::Default(PlayerPrefs::with_window_defaults(window_defaults));
        };
        let parsed = std::str::from_utf8(raw)
            .map_err(|e| format!("not valid UTF-8: {e}"))
            .and_then(|text| PlayerPrefs::from_json(text, window_defaults));
        match parsed {
            Ok(prefs) => PrefsLoadOutcome::Loaded(prefs),
            Err(why) => PrefsLoadOutcome::Recovered {
                prefs: PlayerPrefs::with_window_defaults(window_defaults),
                backup_bytes: raw.to_vec(),
                diagnostic: format!("{PREFS_FILE} could not be read ({why}); backed up to {PREFS_BAD_FILE} and reset to defaults"),
            },
        }
    }

    /// Parses **Player Prefs** from a JSON object string, preserving unknown top-level keys
    /// losslessly and seeding omitted window fields from `window_defaults`.
    pub fn from_json(text: &str, window_defaults: WindowPrefs) -> Result<Self, String> {
        let root = match parse_json(text)? {
            PrefsValue::Object(obj) => obj,
            _ => return Err("top-level JSON value must be an object".into()),
        };

        let mut prefs = PlayerPrefs::with_window_defaults(window_defaults);

        for (key, value) in root.entries {
            match key.as_str() {
                "audio" => {
                    if let PrefsValue::Object(obj) = value {
                        if let Some(v) = obj.get_f64("master") {
                            prefs.audio.master = clamp_unit(v as f32);
                        }
                        if let Some(v) = obj.get_f64("music") {
                            prefs.audio.music = clamp_unit(v as f32);
                        }
                        if let Some(v) = obj.get_f64("effects") {
                            prefs.audio.effects = clamp_unit(v as f32);
                        }
                        if let Some(v) = obj.get_f64("interface") {
                            prefs.audio.interface = clamp_unit(v as f32);
                        }
                    }
                }
                "window" => {
                    if let PrefsValue::Object(obj) = value {
                        if let Some(mode) = obj.get_str("mode").and_then(WindowMode::from_name) {
                            prefs.window.mode = mode;
                        }
                        if let Some(vsync) = obj.get_bool("vsync") {
                            prefs.window.vsync = vsync;
                        }
                    }
                }
                "language" => match value {
                    PrefsValue::String(s) => {
                        let trimmed = s.trim();
                        prefs.language = if trimmed.is_empty() { None } else { Some(trimmed.to_owned()) };
                    }
                    PrefsValue::Null => prefs.language = None,
                    _ => {}
                },
                "comfort" => {
                    if let PrefsValue::Object(obj) = value {
                        if let Some(reduce) = obj.get_bool("reduce_flashes") {
                            prefs.comfort.reduce_flashes = reduce;
                        }
                        if let Some(shake) = obj.get_f64("shake_scale") {
                            prefs.comfort.shake_scale = clamp_unit(shake as f32);
                        }
                    }
                }
                "bindings" => {
                    if let PrefsValue::Object(obj) = value {
                        for (action, list) in obj.entries {
                            if let PrefsValue::Array(items) = list {
                                let buttons: Vec<Button> = items
                                    .iter()
                                    .filter_map(|v| v.as_str().and_then(Button::from_pref_token))
                                    .collect();
                                prefs.bindings.insert(action, buttons);
                            }
                        }
                    }
                }
                "game" => {
                    if let PrefsValue::Object(obj) = value {
                        prefs.game = obj;
                    }
                }
                _ => {
                    prefs.unknown.set(key, value);
                }
            }
        }

        Ok(prefs)
    }

    /// Serializes **Player Prefs** as pretty-printed RFC 8259 JSON, preserving unknown top-level
    /// keys and the game-owned extension object.
    pub fn to_json_pretty(&self) -> String {
        let mut root = PrefsObject::new();

        let mut audio = PrefsObject::new();
        audio.set("master", f64::from(self.audio.master));
        audio.set("music", f64::from(self.audio.music));
        audio.set("effects", f64::from(self.audio.effects));
        audio.set("interface", f64::from(self.audio.interface));
        root.set("audio", audio);

        let mut window = PrefsObject::new();
        window.set("mode", self.window.mode.as_str());
        window.set("vsync", self.window.vsync);
        root.set("window", window);

        match &self.language {
            Some(code) => root.set("language", code.as_str()),
            None => root.set("language", PrefsValue::Null),
        }

        let mut comfort = PrefsObject::new();
        comfort.set("reduce_flashes", self.comfort.reduce_flashes);
        comfort.set("shake_scale", f64::from(self.comfort.shake_scale));
        root.set("comfort", comfort);

        let mut bindings = PrefsObject::new();
        for (action, buttons) in &self.bindings {
            let list: Vec<PrefsValue> = buttons.iter().map(|b| PrefsValue::String(b.to_pref_token().to_owned())).collect();
            bindings.set(action.as_str(), list);
        }
        root.set("bindings", bindings);

        root.set("game", self.game.clone());

        for (k, v) in &self.unknown.entries {
            root.set(k.clone(), v.clone());
        }

        let mut out = String::new();
        write_json_pretty(&PrefsValue::Object(root), 0, &mut out);
        out.push('\n');
        out
    }

    pub fn audio(&self) -> AudioPrefs {
        self.audio
    }

    pub fn window(&self) -> WindowPrefs {
        self.window
    }

    pub fn window_mode(&self) -> WindowMode {
        self.window.mode
    }

    pub fn vsync(&self) -> bool {
        self.window.vsync
    }

    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    pub fn comfort(&self) -> ComfortPrefs {
        self.comfort
    }

    pub fn reduce_flashes(&self) -> bool {
        self.comfort.reduce_flashes
    }

    pub fn shake_scale(&self) -> f32 {
        self.comfort.shake_scale
    }

    pub fn bindings(&self) -> &BTreeMap<String, Vec<Button>> {
        &self.bindings
    }

    pub fn binding(&self, action: &str) -> Option<&[Button]> {
        self.bindings.get(action).map(Vec::as_slice)
    }

    /// Game-owned JSON extension object stored under `"game"` in `prefs.json`.
    pub fn game(&self) -> &PrefsObject {
        &self.game
    }

    /// Mutable access to the game-owned JSON extension object.
    pub fn game_mut(&mut self) -> &mut PrefsObject {
        &mut self.game
    }

    /// Unknown top-level JSON fields preserved losslessly across load/save.
    pub fn unknown_fields(&self) -> &PrefsObject {
        &self.unknown
    }

    pub fn set_master_volume(&mut self, volume: f32) {
        self.audio.master = clamp_unit(volume);
    }

    pub fn set_music_volume(&mut self, volume: f32) {
        self.audio.music = clamp_unit(volume);
    }

    pub fn set_effects_volume(&mut self, volume: f32) {
        self.audio.effects = clamp_unit(volume);
    }

    pub fn set_interface_volume(&mut self, volume: f32) {
        self.audio.interface = clamp_unit(volume);
    }

    pub fn set_window_mode(&mut self, mode: WindowMode) {
        self.window.mode = mode;
    }

    pub fn set_vsync(&mut self, vsync: bool) {
        self.window.vsync = vsync;
    }

    pub fn set_language(&mut self, code: impl Into<String>) {
        let code = code.into();
        let trimmed = code.trim();
        self.language = if trimmed.is_empty() { None } else { Some(trimmed.to_owned()) };
    }

    pub fn clear_language(&mut self) {
        self.language = None;
    }

    pub fn set_reduce_flashes(&mut self, on: bool) {
        self.comfort.reduce_flashes = on;
    }

    pub fn set_shake_scale(&mut self, scale: f32) {
        self.comfort.shake_scale = clamp_unit(scale);
    }

    pub fn set_binding(&mut self, action: impl Into<String>, buttons: Vec<Button>) {
        self.bindings.insert(action.into(), buttons);
    }

    pub fn clear_binding(&mut self, action: &str) -> Option<Vec<Button>> {
        self.bindings.remove(action)
    }

    pub fn clear_all_bindings(&mut self) {
        self.bindings.clear();
    }

    pub fn set_game(&mut self, key: impl Into<String>, value: impl Into<PrefsValue>) {
        self.game.set(key, value);
    }

    pub fn remove_game(&mut self, key: &str) -> Option<PrefsValue> {
        self.game.remove(key)
    }

    /// Resets engine-owned fields to defaults (using `window_defaults`), preserving unknown
    /// top-level JSON keys.
    pub fn reset_defaults(&mut self, window_defaults: WindowPrefs) {
        self.audio = AudioPrefs::default();
        self.window = window_defaults;
        self.language = None;
        self.comfort = ComfortPrefs::default();
        self.bindings.clear();
        self.game.clear();
    }
}

// ================================================================================================
// Zero-dependency RFC 8259 JSON parser & pretty-printer
// ================================================================================================

pub(crate) fn parse_json(src: &str) -> Result<PrefsValue, String> {
    let mut p = JsonParser { src, bytes: src.as_bytes(), pos: 0 };
    p.skip_ws();
    let val = p.parse_value(0)?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(format!("unexpected trailing content at byte {}", p.pos));
    }
    Ok(val)
}

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<PrefsValue, String> {
        if depth > MAX_JSON_DEPTH {
            return Err("JSON nesting exceeds maximum depth".into());
        }
        self.skip_ws();
        let b = self.peek().ok_or_else(|| format!("unexpected end of JSON at byte {}", self.pos))?;
        match b {
            b'{' => self.parse_object(depth + 1).map(PrefsValue::Object),
            b'[' => self.parse_array(depth + 1).map(PrefsValue::Array),
            b'"' => self.parse_string().map(PrefsValue::String),
            b't' => self.expect_literal(b"true").map(|()| PrefsValue::Bool(true)),
            b'f' => self.expect_literal(b"false").map(|()| PrefsValue::Bool(false)),
            b'n' => self.expect_literal(b"null").map(|()| PrefsValue::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(format!("unexpected byte {:?} at byte {}", b as char, self.pos)),
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!("invalid literal at byte {}", self.pos))
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<PrefsObject, String> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut obj = PrefsObject::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(obj);
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected string key at byte {}", self.pos));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected ':' at byte {}", self.pos));
            }
            self.pos += 1;
            let value = self.parse_value(depth)?;
            obj.set(key, value);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(obj);
                }
                _ => return Err(format!("expected ',' or '}}' at byte {}", self.pos)),
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<Vec<PrefsValue>, String> {
        self.pos += 1; // '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(items);
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(items);
                }
                _ => return Err(format!("expected ',' or ']' at byte {}", self.pos)),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.pos += 1; // '"'
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self.bytes.get(self.pos).ok_or("unterminated string escape")?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return Err(format!("unpaired high surrogate at byte {}", self.pos));
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err(format!("invalid low surrogate at byte {}", self.pos));
                            }
                            let cp = 0x10000 + ((u32::from(code) - 0xD800) << 10) + (u32::from(low) - 0xDC00);
                            let ch = char::from_u32(cp).ok_or("invalid Unicode scalar")?;
                            out.push(ch);
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return Err(format!("unexpected low surrogate at byte {}", self.pos));
                        } else {
                            let ch = char::from_u32(u32::from(code)).ok_or("invalid Unicode scalar")?;
                            out.push(ch);
                        }
                    }
                    _ => return Err(format!("invalid string escape '\\{}' at byte {}", esc as char, self.pos - 1)),
                }
            } else if b < 0x20 {
                return Err(format!("unescaped control character at byte {}", self.pos));
            } else {
                // Copy a contiguous run of unescaped UTF-8 bytes in O(run_len) without re-validating.
                let start = self.pos;
                self.pos += 1;
                while self.pos < self.bytes.len() {
                    let nb = self.bytes[self.pos];
                    if nb == b'"' || nb == b'\\' || nb < 0x20 {
                        break;
                    }
                    self.pos += 1;
                }
                out.push_str(&self.src[start..self.pos]);
            }
        }
        Err("unterminated JSON string".into())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let slice = self.bytes.get(self.pos..self.pos + 4).ok_or("truncated \\u escape")?;
        let text = std::str::from_utf8(slice).map_err(|_| "invalid \\u escape")?;
        let val = u16::from_str_radix(text, 16).map_err(|_| format!("invalid hex escape {text:?}"))?;
        self.pos += 4;
        Ok(val)
    }

    fn parse_number(&mut self) -> Result<PrefsValue, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if self.peek().is_some_and(|b| b.is_ascii_digit()) {
                    return Err(format!("leading zero in number at byte {start}"));
                }
            }
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid number at byte {start}")),
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            if !self.peek().is_some_and(|b| b.is_ascii_digit()) {
                return Err(format!("expected digit after decimal point at byte {}", self.pos));
            }
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !self.peek().is_some_and(|b| b.is_ascii_digit()) {
                return Err(format!("expected exponent digit at byte {}", self.pos));
            }
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| "invalid number UTF-8")?;
        if !is_float && let Ok(i) = raw.parse::<i64>() {
            return Ok(PrefsValue::Int(i));
        }
        let f: f64 = raw.parse().map_err(|_| format!("invalid float {raw:?}"))?;
        if !f.is_finite() {
            return Err(format!("non-finite float {raw:?}"));
        }
        Ok(PrefsValue::Float(f))
    }
}

fn write_indent(depth: usize, out: &mut String) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_json_float(f: f64, out: &mut String) {
    if !f.is_finite() {
        out.push_str("null");
        return;
    }
    let clean = if f == 0.0 { 0.0 } else { f };
    let start = out.len();
    let _ = write!(out, "{clean}");
    if !out[start..].contains(['.', 'e', 'E']) {
        out.push_str(".0");
    }
}

fn write_json_pretty(val: &PrefsValue, depth: usize, out: &mut String) {
    match val {
        PrefsValue::Null => out.push_str("null"),
        PrefsValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        PrefsValue::Int(n) => {
            let _ = write!(out, "{n}");
        }
        PrefsValue::Float(f) => write_json_float(*f, out),
        PrefsValue::String(s) => write_json_string(s, out),
        PrefsValue::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            let compact = items.iter().all(|v| !matches!(v, PrefsValue::Array(_) | PrefsValue::Object(_)));
            if compact {
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write_json_pretty(item, depth + 1, out);
                }
            } else {
                out.push('\n');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(",\n");
                    }
                    write_indent(depth + 1, out);
                    write_json_pretty(item, depth + 1, out);
                }
                out.push('\n');
                write_indent(depth, out);
            }
            out.push(']');
        }
        PrefsValue::Object(obj) => {
            if obj.entries.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for (i, (k, v)) in obj.entries.iter().enumerate() {
                if i > 0 {
                    out.push_str(",\n");
                }
                write_indent(depth + 1, out);
                write_json_string(k, out);
                out.push_str(": ");
                write_json_pretty(v, depth + 1, out);
            }
            out.push('\n');
            write_indent(depth, out);
            out.push('}');
        }
    }
}
