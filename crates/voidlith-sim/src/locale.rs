//! Flat pixel-font localization and offline locale/BMFont validation (ADR-0016).
//!
//! Pure-CPU, zero-dependency implementation (no GPU, window, audio, Lua, or `serde_json`):
//! - Flat per-locale JSON string tables (`assets/lang/<code>.json`) loaded via `crate::files`
//!   so loose disk directories and mounted `Pack` asset packs work identically.
//! - `{name}` placeholder interpolation preserving **Rich Text** markup tags, `{action}` hint
//!   placeholders, and escaped `{{` / `}}` braces.
//! - Deterministic fallback chain: active locale -> default locale -> raw key string.
//! - Localized `hint` templates resolving locale keys and inline `{tr:key}` references before
//!   expanding device control labels via `Input::hint_on`.
//! - Offline validation (`validate_locales`) flagging keys missing compared to the default locale
//!   and characters missing from project BMFont glyph sets (after stripping **Rich Text** markup
//!   and `{name}` placeholders).

use crate::assets::bmfont::BmFont;
use crate::files;
use crate::input::{Input, InputDevice};
use crate::prefs::{PrefsValue, parse_json};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

/// Default directory relative to the game folder where per-locale `.json` tables live.
pub const DEFAULT_LANG_DIR: &str = "assets/lang";

/// Default fallback locale code when no other default locale is configured.
pub const DEFAULT_LOCALE: &str = "en";

/// One flat key-to-string localization table (loaded from a single `<code>.json` file).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocaleTable {
    strings: BTreeMap<String, String>,
}

impl LocaleTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses a flat JSON object (`{ "key": "value", ... }`) into a `LocaleTable`.
    /// Rejects non-object top-level JSON and any non-string entry value.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let root = match parse_json(text)? {
            PrefsValue::Object(obj) => obj,
            _ => return Err("locale file top-level JSON value must be an object".into()),
        };
        let mut strings = BTreeMap::new();
        for (key, value) in root.iter() {
            match value {
                PrefsValue::String(s) => {
                    strings.insert(key.to_owned(), s.clone());
                }
                _ => {
                    return Err(format!(
                        "locale key {key:?} must map to a flat string value (nested objects, arrays, and primitives are not allowed)"
                    ));
                }
            }
        }
        Ok(Self { strings })
    }

    /// Loads one locale JSON table through `crate::files` (disk or mounted `Pack`).
    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        let text = files::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_json(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) -> Option<String> {
        self.strings.insert(key.into(), value.into())
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.strings.get(key).map(String::as_str)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.strings.contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.strings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.strings.keys().map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.strings.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }
}

/// Active localization state holding loaded per-locale tables, a default fallback locale, and
/// an optional active language code (synced with **Player Prefs** in the engine).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Localization {
    default_locale: Cow<'static, str>,
    active_language: Option<String>,
    tables: BTreeMap<String, LocaleTable>,
}

impl Default for Localization {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl Localization {
    /// Empty localization state with default locale `"en"`, usable as a `static` fallback.
    pub const EMPTY: Localization = Localization {
        default_locale: Cow::Borrowed(DEFAULT_LOCALE),
        active_language: None,
        tables: BTreeMap::new(),
    };

    /// Creates an empty `Localization` with the given default fallback locale code.
    pub fn new(default_locale: impl Into<String>) -> Self {
        let code = default_locale.into();
        let trimmed = code.trim();
        let default_locale = if trimmed.is_empty() {
            Cow::Borrowed(DEFAULT_LOCALE)
        } else {
            Cow::Owned(trimmed.to_owned())
        };
        Self { default_locale, active_language: None, tables: BTreeMap::new() }
    }

    /// Loads every `<code>.json` locale table from `dir` via `crate::files` (loose disk directory
    /// or mounted `Pack`), setting `default_locale` as the fallback locale.
    pub fn load_dir(dir: impl AsRef<Path>, default_locale: impl Into<String>) -> Result<Self, String> {
        let mut loc = Self::new(default_locale);
        loc.load_from_dir(dir)?;
        Ok(loc)
    }

    /// Loads every `<code>.json` file directly inside `dir` via `crate::files`, returning how
    /// many locale tables were loaded. Existing active/default locale settings are preserved.
    pub fn load_from_dir(&mut self, dir: impl AsRef<Path>) -> Result<usize, String> {
        let dir = dir.as_ref();
        let mut loaded = 0usize;
        for name in files::list_dir(dir) {
            let Some(code) = locale_code_from_filename(&name) else { continue };
            let path = dir.join(&name);
            let table = LocaleTable::load(&path)?;
            self.tables.insert(code.to_owned(), table);
            loaded += 1;
        }
        Ok(loaded)
    }

    /// Loads a single locale file through `crate::files` under `code`.
    pub fn load_locale(&mut self, code: impl Into<String>, path: impl AsRef<Path>) -> Result<(), String> {
        let table = LocaleTable::load(path)?;
        self.add_table(code, table);
        Ok(())
    }

    /// Inserts or replaces an in-memory `LocaleTable` for `code`.
    pub fn add_table(&mut self, code: impl Into<String>, table: LocaleTable) {
        let code = code.into();
        let trimmed = code.trim();
        if !trimmed.is_empty() {
            self.tables.insert(trimmed.to_owned(), table);
        }
    }

    /// Clears all loaded locale tables while preserving default and active language settings.
    pub fn clear(&mut self) {
        self.tables.clear();
    }

    pub fn default_locale(&self) -> &str {
        self.default_locale.as_ref()
    }

    pub fn set_default_locale(&mut self, code: impl Into<String>) {
        let code = code.into();
        let trimmed = code.trim();
        self.default_locale = if trimmed.is_empty() {
            Cow::Borrowed(DEFAULT_LOCALE)
        } else {
            Cow::Owned(trimmed.to_owned())
        };
    }

    /// Explicit active language override, if set (mirrors `PlayerPrefs::language`).
    pub fn language(&self) -> Option<&str> {
        self.active_language.as_deref()
    }

    /// Effective active locale code: explicit language override when set, otherwise `default_locale`.
    pub fn active_locale(&self) -> &str {
        self.active_language.as_deref().unwrap_or(self.default_locale.as_ref())
    }

    /// Sets the active language override (trimmed; empty string clears to default locale).
    pub fn set_language(&mut self, code: impl Into<String>) {
        let code = code.into();
        let trimmed = code.trim();
        self.active_language = if trimmed.is_empty() { None } else { Some(trimmed.to_owned()) };
    }

    /// Clears the active language override so lookups use `default_locale`.
    pub fn clear_language(&mut self) {
        self.active_language = None;
    }

    /// Syncs the active language override from an optional code (such as `PlayerPrefs::language`).
    pub fn sync_language(&mut self, language: Option<&str>) {
        match language.map(str::trim).filter(|s| !s.is_empty()) {
            Some(code) => self.active_language = Some(code.to_owned()),
            None => self.active_language = None,
        }
    }

    pub fn has_locale(&self, code: &str) -> bool {
        self.tables.contains_key(code)
    }

    pub fn table(&self, code: &str) -> Option<&LocaleTable> {
        self.tables.get(code)
    }

    pub fn tables(&self) -> &BTreeMap<String, LocaleTable> {
        &self.tables
    }

    /// Sorted list of loaded locale codes.
    pub fn available_locales(&self) -> Vec<&str> {
        self.tables.keys().map(String::as_str).collect()
    }

    /// Looks up `key` in the active locale, falling back to `default_locale`.
    /// Returns `None` if neither table defines `key`.
    pub fn lookup(&self, key: &str) -> Option<&str> {
        if let Some(code) = self.active_language.as_deref()
            && let Some(val) = self.tables.get(code).and_then(|t| t.get(key))
        {
            return Some(val);
        }
        self.tables.get(self.default_locale.as_ref()).and_then(|t| t.get(key))
    }

    /// Zero-allocation raw template lookup with full fallback chain:
    /// active locale -> default locale -> `key`.
    pub fn get<'a>(&'a self, key: &'a str) -> &'a str {
        self.lookup(key).unwrap_or(key)
    }

    /// Translates `key` through the active -> default -> raw-key fallback chain and substitutes
    /// `{name}` placeholders from `args` into `out` in a single pass with zero heap allocations.
    ///
    /// Unknown `{...}` tokens (including **Rich Text** tags like `{color:#ffdd00}` / `{/}` and
    /// `Input::hint` action tokens like `{jump}`) and escaped `{{` / `}}` pairs are left intact.
    pub fn write_tr(&self, key: &str, args: &[(&str, &str)], out: &mut impl std::fmt::Write) {
        let template = self.get(key);
        write_interpolated(template, args, out);
    }

    /// Translates `key` through the active -> default -> raw-key fallback chain and substitutes
    /// `{name}` placeholders from `args` in a single pass.
    ///
    /// Unknown `{...}` tokens (including **Rich Text** tags like `{color:#ffdd00}` / `{/}` and
    /// `Input::hint` action tokens like `{jump}`) and escaped `{{` / `}}` pairs are left intact.
    pub fn tr(&self, key: &str, args: &[(&str, &str)]) -> String {
        let template = self.get(key);
        interpolate(template, args)
    }

    /// Resolves a localized control-hint template for the input's active device (`Input::device`).
    ///
    /// `template_or_key` may be either a localization key (whose translated string contains
    /// `{action}` placeholders such as `"{move} Move  {jump} Jump"`) or a literal template
    /// containing inline `{tr:key}` references (such as `"{jump} {tr:action.jump}"`).
    pub fn hint(&self, input: &Input, template_or_key: &str) -> String {
        self.hint_with_on(input, template_or_key, &[], input.device())
    }

    /// Like `Localization::hint`, for a specific `InputDevice`.
    pub fn hint_on(&self, input: &Input, template_or_key: &str, device: InputDevice) -> String {
        self.hint_with_on(input, template_or_key, &[], device)
    }

    /// Like `Localization::hint`, also substituting `{name}` placeholders from `args`.
    pub fn hint_with(&self, input: &Input, template_or_key: &str, args: &[(&str, &str)]) -> String {
        self.hint_with_on(input, template_or_key, args, input.device())
    }

    /// Resolves a localized hint template with `{name}` arguments for a specific `InputDevice`.
    pub fn hint_with_on(&self, input: &Input, template_or_key: &str, args: &[(&str, &str)], device: InputDevice) -> String {
        let base = self.lookup(template_or_key).unwrap_or(template_or_key);
        let expanded = expand_inline_tr(base, self);
        let interpolated = interpolate(&expanded, args);
        input.hint_on(&interpolated, device)
    }
}

/// Extracts the locale code from a `<name>.json` file name (ASCII case-insensitive `.json`).
pub fn locale_code_from_filename(name: &str) -> Option<&str> {
    if name.len() <= 5 {
        return None;
    }
    let split = name.len() - 5;
    if name.as_bytes()[split..].eq_ignore_ascii_case(b".json") {
        let stem = &name[..split];
        (!stem.is_empty()).then_some(stem)
    } else {
        None
    }
}

fn find_brace_close(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'}' => return Some(i),
            b'{' | b'\n' => return None,
            _ => i += 1,
        }
    }
    None
}

/// Single-pass `{name}` placeholder substitution into `out`, preserving `{{` / `}}` escapes and
/// unknown `{...}` tokens without heap allocation.
fn write_interpolated(template: &str, args: &[(&str, &str)], out: &mut impl std::fmt::Write) {
    if args.is_empty() || !template.contains('{') {
        let _ = out.write_str(template);
        return;
    }
    let bytes = template.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        match bytes[pos] {
            b'{' => {
                if bytes.get(pos + 1) == Some(&b'{') {
                    let _ = out.write_str("{{");
                    pos += 2;
                    continue;
                }
                if let Some(close) = find_brace_close(bytes, pos + 1) {
                    let name = &template[pos + 1..close];
                    if let Some((_, val)) = args.iter().find(|(k, _)| *k == name) {
                        let _ = out.write_str(val);
                        pos = close + 1;
                        continue;
                    }
                }
                let _ = out.write_char('{');
                pos += 1;
            }
            b'}' => {
                if bytes.get(pos + 1) == Some(&b'}') {
                    let _ = out.write_str("}}");
                    pos += 2;
                } else {
                    let _ = out.write_char('}');
                    pos += 1;
                }
            }
            _ => {
                let start = pos;
                pos += 1;
                while pos < bytes.len() && bytes[pos] != b'{' && bytes[pos] != b'}' {
                    pos += 1;
                }
                let _ = out.write_str(&template[start..pos]);
            }
        }
    }
}

/// Single-pass `{name}` placeholder substitution preserving `{{` / `}}` escapes and unknown `{...}`.
fn interpolate(template: &str, args: &[(&str, &str)]) -> String {
    if args.is_empty() || !template.contains('{') {
        return template.to_owned();
    }
    let mut out = String::with_capacity(template.len());
    write_interpolated(template, args, &mut out);
    out
}

/// Expands `{tr:some.key}` references inside a hint template using `locale` (single pass).
fn expand_inline_tr<'a>(template: &'a str, locale: &Localization) -> Cow<'a, str> {
    if !template.contains("{tr:") {
        return Cow::Borrowed(template);
    }
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len());
    let mut pos = 0;
    while pos < bytes.len() {
        if bytes[pos] == b'{' {
            if bytes.get(pos + 1) == Some(&b'{') {
                out.push_str("{{");
                pos += 2;
                continue;
            }
            if let Some(close) = find_brace_close(bytes, pos + 1)
                && let Some(key) = template[pos + 1..close].strip_prefix("tr:")
                && !key.is_empty()
            {
                out.push_str(locale.get(key));
                pos = close + 1;
                continue;
            }
            out.push('{');
            pos += 1;
        } else {
            let ch = template[pos..].chars().next().expect("valid UTF-8");
            out.push(ch);
            pos += ch.len_utf8();
        }
    }
    Cow::Owned(out)
}

// ================================================================================================
// Offline Pure-CPU Validation (Missing Keys + BMFont Glyph Coverage)
// ================================================================================================

/// A single character present in a locale string that none of the project's BMFonts provide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingGlyph {
    pub ch: char,
    /// Sorted list of locale keys whose values reference `ch`.
    pub keys: Vec<String>,
}

/// One offline validation error returned by `validate_locales`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocaleIssue {
    /// The expected default locale table is missing from the checked locale set.
    MissingDefaultLocale {
        default_locale: String,
        available: Vec<String>,
    },
    /// A locale table is missing keys defined in `default_locale`.
    MissingKeys {
        locale: String,
        default_locale: String,
        keys: Vec<String>,
    },
    /// A locale table uses visible characters that no project BMFont contains.
    MissingGlyphs {
        locale: String,
        missing: Vec<MissingGlyph>,
    },
}

impl LocaleIssue {
    /// Locale code associated with this issue.
    pub fn locale(&self) -> &str {
        match self {
            LocaleIssue::MissingDefaultLocale { default_locale, .. } => default_locale.as_str(),
            LocaleIssue::MissingKeys { locale, .. } | LocaleIssue::MissingGlyphs { locale, .. } => locale.as_str(),
        }
    }
}

impl fmt::Display for LocaleIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LocaleIssue::MissingDefaultLocale { default_locale, available } => {
                write!(
                    f,
                    "default locale '{default_locale}' is missing (available: {})",
                    available.join(", ")
                )
            }
            LocaleIssue::MissingKeys { locale, default_locale, keys } => {
                let shown: Vec<&str> = keys.iter().take(12).map(String::as_str).collect();
                let extra = keys.len().saturating_sub(shown.len());
                write!(
                    f,
                    "locale '{locale}' is missing {} key(s) from '{default_locale}': {}",
                    keys.len(),
                    shown.join(", ")
                )?;
                if extra > 0 {
                    write!(f, " (+{extra} more)")?;
                }
                Ok(())
            }
            LocaleIssue::MissingGlyphs { locale, missing } => {
                let shown: Vec<String> = missing
                    .iter()
                    .take(12)
                    .map(|m| {
                        let sample = m.keys.first().map(String::as_str).unwrap_or("");
                        format!("{:?} (U+{:04X}, in '{sample}')", m.ch, m.ch as u32)
                    })
                    .collect();
                let extra = missing.len().saturating_sub(shown.len());
                write!(
                    f,
                    "locale '{locale}' uses {} character(s) missing from BMFont glyph sets: {}",
                    missing.len(),
                    shown.join(", ")
                )?;
                if extra > 0 {
                    write!(f, " (+{extra} more)")?;
                }
                Ok(())
            }
        }
    }
}

fn is_bracket_markup_tag(inner: &str) -> bool {
    matches!(inner, "/" | "/color" | "/c" | "/wave" | "/shake" | "wave" | "shake")
        || inner.starts_with("color:")
        || inner.starts_with("c:")
        || inner.starts_with("wave:")
        || inner.starts_with("shake:")
        || inner.starts_with("icon:")
}

fn find_bracket_close(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b']' => return Some(i),
            b'[' | b'\n' => return None,
            _ => i += 1,
        }
    }
    None
}

/// Strips **Rich Text** inline markup tags (`{color:...}`, `{icon:...}`, `{wave...}`, `{shake...}`,
/// `{/...}`, and bracket forms `[color:...]`, `[icon:...]`, `[/...]`) and `{name}` placeholder
/// tokens so only visible literal text remains for BMFont glyph-coverage checks.
///
/// Escaped braces (`{{`, `}}`) unescape to literal `{` and `}`, and literal brackets like `[OK]`
/// are preserved.
pub fn strip_markup_and_placeholders(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while pos < bytes.len() {
        match bytes[pos] {
            b'{' => {
                if bytes.get(pos + 1) == Some(&b'{') {
                    out.push('{');
                    pos += 2;
                    continue;
                }
                if let Some(close) = find_brace_close(bytes, pos + 1) {
                    pos = close + 1;
                    continue;
                }
                out.push('{');
                pos += 1;
            }
            b'}' => {
                if bytes.get(pos + 1) == Some(&b'}') {
                    out.push('}');
                    pos += 2;
                } else {
                    out.push('}');
                    pos += 1;
                }
            }
            b'[' => {
                if let Some(close) = find_bracket_close(bytes, pos + 1)
                    && is_bracket_markup_tag(&text[pos + 1..close])
                {
                    pos = close + 1;
                    continue;
                }
                out.push('[');
                pos += 1;
            }
            _ => {
                let ch = text[pos..].chars().next().expect("valid UTF-8");
                out.push(ch);
                pos += ch.len_utf8();
            }
        }
    }
    out
}

/// Validates a set of locale tables against `default_locale` and optional project BMFonts:
/// 1. Flags every key present in `default_locale` that is missing from any other locale.
/// 2. When `fonts` is non-empty, strips **Rich Text** markup tags and `{name}` placeholders from
///    every locale value and flags any visible non-space character absent from the union of all
///    BMFont glyph sets.
pub fn validate_locales(tables: &BTreeMap<String, LocaleTable>, default_locale: &str, fonts: &[BmFont]) -> Vec<LocaleIssue> {
    if tables.is_empty() {
        return Vec::new();
    }
    let mut issues = Vec::new();

    match tables.get(default_locale) {
        None => {
            issues.push(LocaleIssue::MissingDefaultLocale {
                default_locale: default_locale.to_owned(),
                available: tables.keys().cloned().collect(),
            });
        }
        Some(default_table) => {
            for (locale, table) in tables {
                if locale == default_locale {
                    continue;
                }
                let missing_keys: Vec<String> = default_table
                    .keys()
                    .filter(|key| !table.contains_key(key))
                    .map(str::to_owned)
                    .collect();
                if !missing_keys.is_empty() {
                    issues.push(LocaleIssue::MissingKeys {
                        locale: locale.clone(),
                        default_locale: default_locale.to_owned(),
                        keys: missing_keys,
                    });
                }
            }
        }
    }

    if !fonts.is_empty() {
        let mut covered = BTreeSet::new();
        for font in fonts {
            for glyph in &font.chars {
                covered.insert(glyph.ch);
            }
        }

        for (locale, table) in tables {
            let mut missing_by_char: BTreeMap<char, Vec<String>> = BTreeMap::new();
            for (key, value) in table.iter() {
                let visible = strip_markup_and_placeholders(value);
                for ch in visible.chars() {
                    if ch.is_control() || ch == ' ' {
                        continue;
                    }
                    if !covered.contains(&ch) {
                        let entry = missing_by_char.entry(ch).or_default();
                        if entry.last().map(String::as_str) != Some(key) {
                            entry.push(key.to_owned());
                        }
                    }
                }
            }
            if !missing_by_char.is_empty() {
                let missing = missing_by_char
                    .into_iter()
                    .map(|(ch, keys)| MissingGlyph { ch, keys })
                    .collect();
                issues.push(LocaleIssue::MissingGlyphs { locale: locale.clone(), missing });
            }
        }
    }

    issues
}

/// Convenience wrapper running `validate_locales` on a loaded `Localization`.
pub fn validate_localization(locales: &Localization, fonts: &[BmFont]) -> Vec<LocaleIssue> {
    validate_locales(locales.tables(), locales.default_locale(), fonts)
}
