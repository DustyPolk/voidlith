//! The values a game tunes while it runs (SPEC 18.4): registered by name on first use, set by
//! the debug panel, read every tick. Like code, they are not in snapshots.

#[cfg(feature = "tuning")]
pub mod file;
#[cfg(feature = "tuning")]
pub mod visit;

use crate::frame::Frame;
use voidlith_sim::color::Color;
#[cfg(feature = "tuning")]
use voidlith_sim::error_sink::{ErrorSink, Overflow};
#[cfg(feature = "tuning")]
use std::collections::HashMap;
use std::ops::RangeInclusive;

/// The most values a game can tune. A name past it is refused: its call returns the default.
pub const MAX_TUNED: usize = 256;
/// Names whose problem was reported, kept so that a call repeated every tick reports once.
#[cfg(feature = "tuning")]
const MAX_REPORTED: usize = 32;
#[cfg(feature = "tuning")]
const MAX_MESSAGES: usize = 8;

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum TuneValue {
    Number(f32),
    Switch(bool),
    Color(Color),
}

#[cfg(feature = "tuning")]
impl TuneValue {
    fn kind(self) -> &'static str {
        match self {
            TuneValue::Number(_) => "a number",
            TuneValue::Switch(_) => "a switch",
            TuneValue::Color(_) => "a colour",
        }
    }

    fn same_kind(self, other: TuneValue) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }

    fn clamped(self, (lo, hi): (f32, f32)) -> TuneValue {
        match self {
            TuneValue::Number(v) => TuneValue::Number(v.max(lo).min(hi)),
            other => other,
        }
    }
}

#[cfg(feature = "tuning")]
#[doc(hidden)]
pub struct Entry {
    /// Copied once, when first registered, and kept for the engine's life: the table never
    /// removes an entry, and the panel holds the name across frames.
    pub name: &'static str,
    pub value: TuneValue,
    /// What the game registered it with, kept in the range: a saved file leaves out a value
    /// equal to it.
    pub default: TuneValue,
    pub range: (f32, f32),
    /// Registered by the game in this run. An unclaimed entry holds a value put in before the
    /// game asked for it, which its first call keeps.
    pub claimed: bool,
}

/// The game's tuned values, on `Engine::tuning`. `ctx.tune`, `frame.tune` and Lua's `tune`
/// read them; the tuning panel sets them.
#[cfg(feature = "tuning")]
pub struct Tuning {
    entries: Vec<Entry>,
    by_name: HashMap<&'static str, u16>,
    version: u32,
    reported: [u64; MAX_REPORTED],
    reported_len: usize,
    errors: ErrorSink,
    file: Option<file::TuningFile>,
    unsaved: &'static [&'static str],
}

#[cfg(feature = "tuning")]
impl Default for Tuning {
    fn default() -> Tuning {
        Tuning {
            entries: Vec::with_capacity(MAX_TUNED),
            by_name: HashMap::with_capacity(MAX_TUNED),
            version: 0,
            reported: [0; MAX_REPORTED],
            reported_len: 0,
            errors: ErrorSink::with_capacity(MAX_MESSAGES, Overflow::DropNew),
            file: None,
            unsaved: &[],
        }
    }
}

#[cfg(feature = "tuning")]
impl Tuning {
    /// The number `name` is set to. The first call registers it with `default` and `range`
    /// and returns `default` kept in the range; later calls ignore both. A full table, or a
    /// name registered as another kind, returns `default` and puts a message on screen.
    pub fn tune(&mut self, name: &str, default: f32, range: RangeInclusive<f32>) -> f32 {
        // A reversed range is turned round and a NaN end is the default, so that no slider
        // or clamp meets an empty range.
        let end = |v: f32| if v.is_nan() { default } else { v };
        let (lo, hi) = (end(*range.start()), end(*range.end()));
        match self.claim(name, TuneValue::Number(default), (lo.min(hi), lo.max(hi))) {
            TuneValue::Number(v) => v,
            _ => default,
        }
    }

    /// A switch: `tune` for a value that is on or off.
    pub fn tune_bool(&mut self, name: &str, default: bool) -> bool {
        match self.claim(name, TuneValue::Switch(default), (0.0, 1.0)) {
            TuneValue::Switch(v) => v,
            _ => default,
        }
    }

    /// A colour: `tune` for a colour, edited in the panel as sRGB bytes.
    pub fn tune_color(&mut self, name: &str, default: Color) -> Color {
        match self.claim(name, TuneValue::Color(default), (0.0, 1.0)) {
            TuneValue::Color(v) => v,
            _ => default,
        }
    }

    /// Names of settings the panel's Save leaves alone: a setting the game assigns by scene (a room's
    /// ambient light) differs from the code's value in some scenes, and would be saved as a change
    /// made in the panel. A name covers its parts: `"gi"` covers `gi.cascades`. The file still loads
    /// them.
    pub fn leave_out_of_save(&mut self, settings: &'static [&'static str]) {
        self.unsaved = settings;
    }

    /// The value of a registered name.
    pub fn get(&self, name: &str) -> Option<TuneValue> {
        self.by_name.get(name).map(|&i| self.entries[i as usize].value)
    }

    /// Sets a registered value, kept in its range, as the panel does. An unknown name or a
    /// value of another kind is an error and changes nothing.
    pub fn set(&mut self, name: &str, value: TuneValue) -> Result<(), String> {
        let &i = self.by_name.get(name).ok_or_else(|| format!("no tuned value is named {name}"))?;
        let e = &mut self.entries[i as usize];
        if !e.value.same_kind(value) {
            return Err(format!("{name} is {}, not {}", e.value.kind(), value.kind()));
        }
        let value = value.clamped(e.range);
        if e.value != value {
            e.value = value;
            self.changed();
        }
        Ok(())
    }

    /// What went wrong with a call, at most 8 messages. The engine shows them on the debug
    /// layer, and prints each once.
    pub fn errors(&self) -> &[String] {
        self.errors.messages()
    }

    pub fn clear_errors(&mut self) {
        self.errors.clear();
    }

    /// The sink behind `errors`, for the debug layer's error panel to keep a mark in.
    #[doc(hidden)]
    pub fn error_sink(&self) -> &ErrorSink {
        &self.errors
    }

    /// Where `name` is in the table, if it is registered as `kind`'s kind.
    #[doc(hidden)]
    pub fn index(&self, name: &str, kind: TuneValue) -> Option<usize> {
        let &i = self.by_name.get(name)?;
        self.entries[i as usize].value.same_kind(kind).then_some(i as usize)
    }

    #[doc(hidden)]
    pub fn value_at(&self, index: usize) -> Option<TuneValue> {
        self.entries.get(index).map(|e| e.value)
    }

    /// Changes at every change of a value, so that a copy can tell it is out of date.
    #[doc(hidden)]
    pub fn version(&self) -> u32 {
        self.version
    }

    #[doc(hidden)]
    pub fn changed(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    #[cfg(feature = "debug-overlay")]
    #[doc(hidden)]
    pub fn entries_mut(&mut self) -> &mut [Entry] {
        &mut self.entries
    }

    /// Lookup or registration: the one step behind the three `tune` calls. Returns a value of
    /// `default`'s kind.
    fn claim(&mut self, name: &str, default: TuneValue, range: (f32, f32)) -> TuneValue {
        if let Some(&i) = self.by_name.get(name) {
            let e = &mut self.entries[i as usize];
            if e.claimed {
                if e.value.same_kind(default) {
                    return e.value;
                }
                let found = e.value;
                self.report_once(name, || replaced(name, found, default));
                return default;
            }
            let found = e.value;
            let value = if found.same_kind(default) { found } else { default }.clamped(range);
            (e.value, e.default, e.range, e.claimed) = (value, default.clamped(range), range, true);
            if value != found {
                self.changed();
                self.report_once(name, || replaced(name, found, value));
            }
            return value;
        }
        if self.entries.len() == MAX_TUNED {
            self.report_once(name, || format!("tune: no room for {name}, {MAX_TUNED} values are tuned already; its default is used"));
            return default;
        }
        let value = default.clamped(range);
        self.push_entry(name, value, value, range, true);
        if value != default {
            self.report_once(name, || replaced(name, default, value));
        }
        value
    }

    fn push_entry(&mut self, name: &str, value: TuneValue, default: TuneValue, range: (f32, f32), claimed: bool) {
        let name: &'static str = Box::leak(name.into());
        self.by_name.insert(name, self.entries.len() as u16);
        self.entries.push(Entry { name, value, default, range, claimed });
    }

    fn report_once(&mut self, name: &str, message: impl FnOnce() -> String) {
        let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
        if self.reported_len == MAX_REPORTED || self.reported[..self.reported_len].contains(&hash) {
            return;
        }
        self.reported[self.reported_len] = hash;
        self.reported_len += 1;
        let message = message();
        eprintln!("voidlith {message}");
        self.errors.push(message);
    }
}

/// The message for a value that `claim` did not keep.
#[cfg(feature = "tuning")]
fn replaced(name: &str, found: TuneValue, value: TuneValue) -> String {
    match (found, value) {
        (TuneValue::Number(f), TuneValue::Number(v)) => format!("tune: {name} was {f}, outside its range; it is {v}"),
        _ => format!("tune: {name} is {}, asked for as {}; its default is used", found.kind(), value.kind()),
    }
}

/// Zero-sized no-op tuning store when the `tuning` feature is disabled: every `tune*` call
/// returns its default with zero heap allocation and no `serde_json` dependency.
#[cfg(not(feature = "tuning"))]
#[derive(Default)]
pub struct Tuning;

#[cfg(not(feature = "tuning"))]
impl Tuning {
    pub fn tune(&mut self, _name: &str, default: f32, _range: RangeInclusive<f32>) -> f32 {
        default
    }

    pub fn tune_bool(&mut self, _name: &str, default: bool) -> bool {
        default
    }

    pub fn tune_color(&mut self, _name: &str, default: Color) -> Color {
        default
    }

    pub fn leave_out_of_save(&mut self, _settings: &'static [&'static str]) {}

    pub fn get(&self, _name: &str) -> Option<TuneValue> {
        None
    }

    pub fn set(&mut self, _name: &str, _value: TuneValue) -> Result<(), String> {
        Err("live tuning cannot be modified: the engine was built without its `tuning` feature".into())
    }

    pub fn errors(&self) -> &[String] {
        &[]
    }

    pub fn clear_errors(&mut self) {}

    #[doc(hidden)]
    pub fn error_sink(&self) -> &voidlith_sim::error_sink::ErrorSink {
        voidlith_sim::error_sink::ErrorSink::none()
    }

    #[doc(hidden)]
    pub fn index(&self, _name: &str, _kind: TuneValue) -> Option<usize> {
        None
    }

    #[doc(hidden)]
    pub fn value_at(&self, _index: usize) -> Option<TuneValue> {
        None
    }

    #[doc(hidden)]
    pub fn version(&self) -> u32 {
        0
    }

    #[doc(hidden)]
    pub fn changed(&mut self) {}

    #[doc(hidden)]
    pub fn load_file(&mut self, _path: &std::path::Path, _gfx: &mut crate::Renderer, _weather_on: bool) {}

    #[doc(hidden)]
    pub fn reload_file(&mut self, _gfx: &mut crate::Renderer, _weather_on: bool) -> bool {
        false
    }

    #[doc(hidden)]
    pub fn check_unclaimed(&mut self) {}
}

/// The same calls in `draw`, so that what is drawn every frame, a light's radius or colour,
/// shows a change while the game is paused. A frame the engine did not make returns the default.
impl<'a> Frame<'a> {
    pub fn tune(&mut self, name: &str, default: f32, range: RangeInclusive<f32>) -> f32 {
        self.tuning.as_mut().map_or(default, |t| t.tune(name, default, range))
    }

    pub fn tune_bool(&mut self, name: &str, default: bool) -> bool {
        self.tuning.as_mut().map_or(default, |t| t.tune_bool(name, default))
    }

    pub fn tune_color(&mut self, name: &str, default: Color) -> Color {
        self.tuning.as_mut().map_or(default, |t| t.tune_color(name, default))
    }

    /// Hands the frame the game's tuned values for `tune` to read.
    pub fn with_tuning(mut self, tuning: &'a mut Tuning) -> Frame<'a> {
        self.tuning = Some(tuning);
        self
    }

    #[doc(hidden)]
    pub fn take_tuning(&mut self) -> Option<&'a mut Tuning> {
        self.tuning.take()
    }

    #[doc(hidden)]
    pub fn put_tuning(&mut self, tuning: &'a mut Tuning) {
        self.tuning = Some(tuning);
    }
}

#[cfg(all(test, feature = "tuning"))]
mod tests {
    use super::*;

    #[test]
    fn a_value_put_in_before_its_first_call_is_kept_clamped_and_checked() {
        let mut t = Tuning::default();
        for (name, value) in [("a", TuneValue::Number(3.0)), ("b", TuneValue::Number(30.0)), ("c", TuneValue::Switch(true))] {
            t.by_name.insert(name, t.entries.len() as u16);
            t.entries.push(Entry { name, value, default: value, range: (0.0, 1.0), claimed: false });
        }
        assert_eq!(t.tune("a", 1.0, 0.0..=10.0), 3.0, "kept");
        assert!(t.errors().is_empty());
        assert_eq!(t.tune("b", 1.0, 0.0..=10.0), 10.0, "kept in the range");
        assert_eq!(t.errors().len(), 1, "with a message: {:?}", t.errors());
        assert_eq!(t.tune("c", 2.0, 0.0..=10.0), 2.0, "another kind gives the default");
        assert_eq!(t.get("c"), Some(TuneValue::Number(2.0)), "which it now holds");
        assert_eq!(t.errors().len(), 2);
        assert_eq!(t.tune("a", 5.0, 4.0..=6.0), 3.0, "later defaults and ranges are ignored");
        assert!(t.tune_bool("a", true), "a claimed name asked for as another kind gives the default");
        assert_eq!(t.get("a"), Some(TuneValue::Number(3.0)), "and keeps its value");
        t.tune_bool("a", true);
        assert_eq!(t.errors().len(), 3, "reported once: {:?}", t.errors());
    }

    #[test]
    fn a_reversed_or_nan_range_does_not_panic() {
        let mut t = Tuning::default();
        assert_eq!(t.tune("x", 15.0, 10.0..=0.0), 10.0, "turned round");
        assert_eq!(t.tune("y", 5.0, f32::NAN..=f32::NAN), 5.0);
        t.set("y", TuneValue::Number(7.0)).unwrap();
        assert_eq!(t.get("y"), Some(TuneValue::Number(5.0)), "a NaN end is the default");
    }
}

#[cfg(all(test, not(feature = "tuning")))]
mod disabled_tests {
    use super::*;

    #[test]
    fn disabled_tuning_is_zero_sized_and_returns_defaults() {
        assert_eq!(std::mem::size_of::<Tuning>(), 0);
        let mut t = Tuning::default();
        assert_eq!(t.tune("hero.speed", 2.5, 0.0..=10.0), 2.5);
        assert!(t.tune_bool("hero.dash", true));
        assert_eq!(t.tune_color("hero.tint", Color::WHITE), Color::WHITE);
        assert_eq!(t.get("hero.speed"), None);
        assert!(t.errors().is_empty());
        assert_eq!(t.version(), 0);
        let err = t.set("hero.speed", TuneValue::Number(3.0)).unwrap_err();
        assert!(err.contains("tuning"), "expected feature error, got: {err}");
    }
}
