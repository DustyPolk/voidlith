//! The tuning file (SPEC 17, 18.4): a JSON file of the engine's settings and the game's tuned
//! values, loaded by the game, applied again when it changes on disk, and written back by the
//! panel's Save row. State is never in it.

use super::visit::{Visitor, World, visit_settings};
use super::{TuneValue, Tuning};
use voidlith_sim::color::Color;
use voidlith_sim::setting_names::{SettingKind, SettingValue, json_kind, parse_color, parse_number};
use voidlith_sim::stamp::{Stamp, stamp};
use crate::{Gi, Renderer, Settings};
use crate::fluid::FluidSettings;
use serde_json::{Map, Number, Value};
use std::fmt;
use std::io::ErrorKind;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

/// Displayed frames between two looks at the file.
const POLL_FRAMES: u32 = 30;
const PREFIX: &str = "tuning file: ";
const FILE_TAG: &str = "tuning_file";

/// The file a game loaded, and what is needed to apply a change to it and to save into it.
#[doc(hidden)]
pub struct TuningFile {
    path: PathBuf,
    stamp: Stamp,
    /// The file as last read or written, to tell which names a new edit changed.
    last: Map<String, Value>,
    /// The code's settings before the file was applied: what a saved value is compared with.
    baseline: Box<Settings>,
    frames: u32,
    /// Names in `settings` that no setting has.
    unknown: Vec<String>,
    reported_unclaimed: bool,
}

/// The number as the shortest decimal that reads back as the same `f32`, so that `0.6` stays
/// `0.6`.
fn number_to(v: f32) -> Value {
    let wide: f64 = v.to_string().parse().unwrap_or(f64::NAN);
    Number::from_f64(wide).map_or(Value::Null, Value::Number)
}

fn color_to(c: Color) -> Value {
    let [r, g, b] = c.to_rgb8();
    Value::String(format!("#{r:02x}{g:02x}{b:02x}"))
}

fn tune_to(v: TuneValue) -> Value {
    match v {
        TuneValue::Number(x) => number_to(x),
        TuneValue::Switch(on) => Value::Bool(on),
        TuneValue::Color(c) => color_to(c),
    }
}

/// The groups the file leaves out: state (it is not like code, 18.4) and the view.
fn saved_group(label: &str) -> bool {
    label != "view"
}

/// Applies the `settings` section by the keys `visit_settings` names. With `since`, only a key
/// whose value differs from the one the file held at the last read.
struct ApplyFile<'a> {
    obj: &'a Map<String, Value>,
    since: Option<&'a Map<String, Value>>,
    problems: &'a mut Vec<String>,
}

impl<'a> ApplyFile<'a> {
    fn value(&self, key: &str) -> Option<&'a Value> {
        let v = self.obj.get(key)?;
        (self.since.and_then(|s| s.get(key)) != Some(v)).then_some(v)
    }

    fn parse(&mut self, key: &str, kind: SettingKind) -> Option<SettingValue> {
        let j = self.value(key)?;
        match kind.parse(key, j) {
            Ok(v) => Some(v),
            Err(e) => {
                self.problems.push(e);
                None
            }
        }
    }

    fn outside(&mut self, key: &str, was: &dyn fmt::Display, now: &dyn fmt::Display) {
        self.problems.push(format!("{key} is {was}, outside its range; it is {now}"));
    }
}

impl Visitor for ApplyFile<'_> {
    fn group(&mut self, label: &str, contents: &mut dyn FnMut(&mut dyn Visitor)) {
        if saved_group(label) {
            contents(self);
        }
    }

    fn state_group(&mut self, _: &str, _: &mut dyn FnMut(&mut dyn Visitor)) {}

    fn number(&mut self, key: &str, v: &mut f32, range: RangeInclusive<f32>) {
        if let Some(SettingValue::Number(x)) = self.parse(key, SettingKind::Number) {
            let kept = x.clamp(*range.start(), *range.end());
            if kept != x {
                self.outside(key, &x, &kept);
            }
            *v = kept;
        }
    }

    fn free(&mut self, key: &str, v: &mut f32, _: f32) {
        if let Some(SettingValue::Number(x)) = self.parse(key, SettingKind::Number) {
            *v = x;
        }
    }

    fn whole(&mut self, key: &str, v: &mut u32, range: RangeInclusive<u32>) {
        if let Some(SettingValue::Whole(x)) = self.parse(key, SettingKind::Whole) {
            let kept = x.clamp(*range.start(), *range.end());
            if kept != x {
                self.outside(key, &x, &kept);
            }
            *v = kept;
        }
    }

    fn switch(&mut self, key: &str, v: &mut bool) {
        if let Some(SettingValue::Switch(x)) = self.parse(key, SettingKind::Switch) {
            *v = x;
        }
    }

    fn color(&mut self, key: &str, v: &mut Color) {
        if let Some(SettingValue::Color(x)) = self.parse(key, SettingKind::Color) {
            *v = x;
        }
    }

    fn choice(&mut self, key: &str, at: &mut usize, names: &[&str]) {
        let Some(j) = self.value(key) else { return };
        let kind = voidlith_sim::setting_names::setting(key)
            .map(|d| d.kind)
            .filter(|k| matches!(k, SettingKind::Choice(c) if *c == names));
        match kind {
            Some(k) => {
                if let Some(SettingValue::Choice(x)) = self.parse(key, k) {
                    *at = x;
                }
            }
            None => match j.as_str().and_then(|s| names.iter().position(|n| *n == s)) {
                Some(x) => *at = x,
                None => self.problems.push(format!("{key} should be one of {}, not {}", names.join(", "), json_kind(j))),
            },
        }
    }

    fn show(&mut self, _: &str, _: fmt::Arguments) {}
}

/// Every key `visit_settings` reaches, in order, with its value as the file writes it.
struct CollectValues(Vec<(String, Value)>);

impl CollectValues {
    fn push(&mut self, key: &str, value: Value) {
        self.0.push((key.to_string(), value));
    }
}

impl Visitor for CollectValues {
    fn group(&mut self, label: &str, contents: &mut dyn FnMut(&mut dyn Visitor)) {
        if saved_group(label) {
            contents(self);
        }
    }

    fn state_group(&mut self, _: &str, _: &mut dyn FnMut(&mut dyn Visitor)) {}

    fn number(&mut self, key: &str, v: &mut f32, _: RangeInclusive<f32>) {
        self.push(key, number_to(*v));
    }

    fn free(&mut self, key: &str, v: &mut f32, _: f32) {
        self.push(key, number_to(*v));
    }

    fn whole(&mut self, key: &str, v: &mut u32, _: RangeInclusive<u32>) {
        self.push(key, Value::from(*v));
    }

    fn switch(&mut self, key: &str, v: &mut bool) {
        self.push(key, Value::Bool(*v));
    }

    fn color(&mut self, key: &str, v: &mut Color) {
        self.push(key, color_to(*v));
    }

    fn choice(&mut self, key: &str, at: &mut usize, names: &[&str]) {
        self.push(key, Value::from(names[(*at).min(names.len().saturating_sub(1))]));
    }

    fn show(&mut self, _: &str, _: fmt::Arguments) {}
}

fn world(weather_on: bool) -> World {
    World { weather_on, weather: 0, wind: 0.0, day: None }
}

fn collect(settings: &Settings, weather_on: bool) -> Vec<(String, Value)> {
    let mut out = CollectValues(Vec::new());
    visit_settings(&mut settings.clone(), &mut world(weather_on), &mut out);
    out.0
}

/// Every name the file may hold under `settings`: the keys of the settings with every optional
/// part switched on, so that `gi.cascades` is known while `gi` is off.
fn known_keys(settings: &Settings) -> Vec<String> {
    let mut all = settings.clone();
    all.gi = Gi::radiance_cascades();
    all.fluid = Some(FluidSettings::default());
    all.ambient_bottom = Some(all.ambient);
    collect(&all, false).into_iter().map(|(k, _)| k).collect()
}

#[cfg(feature = "debug-overlay")]
/// A value to write: where, under which key, and what leaves it out of the file.
#[doc(hidden)]
pub struct Row {
    pub section: &'static str,
    pub key: String,
    pub value: Value,
    /// A value equal to it is taken out of the file instead of written. `None` is always written.
    pub default: Option<Value>,
}

#[cfg(feature = "debug-overlay")]
/// The file with the rows written into it. A value that differs from its default is set where
/// it is, or at the end of its section when new; one equal to its default is removed. Every
/// other name and the order of all are kept, so a file shared by two builds loses nothing.
#[doc(hidden)]
pub fn merge_save(old: Value, rows: &[Row]) -> Value {
    let mut root = match old {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    for row in rows {
        if row.default.as_ref() == Some(&row.value) {
            if let Some(Value::Object(section)) = root.get_mut(row.section) {
                section.shift_remove(&row.key);
            }
            continue;
        }
        let section = root.entry(row.section).or_insert_with(|| Value::Object(Map::new()));
        if !section.is_object() {
            *section = Value::Object(Map::new());
        }
        if let Value::Object(section) = section {
            section.insert(row.key.clone(), row.value.clone());
        }
    }
    Value::Object(root)
}

/// The file as an object. A file that is not there yet is empty: saving makes it.
fn read_object(path: &Path) -> Result<Map<String, Value>, String> {
    let text = match voidlith_sim::files::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    match serde_json::from_str(&text) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(other) => Err(format!("{} holds {}, not an object", path.display(), json_kind(&other))),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn section<'a>(file: &'a Map<String, Value>, name: &str) -> Option<&'a Map<String, Value>> {
    file.get(name).and_then(Value::as_object)
}

fn names_message(count: usize, first: &str, what: &str) -> String {
    match count {
        1 => format!("{what} {first}"),
        n => format!("{what} {first}, and {} more", n - 1),
    }
}

impl Tuning {
    /// The tuning file's message: shown with the others, and printed once (rule R10).
    #[doc(hidden)]
    pub fn file_message(&mut self, message: String) {
        let message = format!("{PREFIX}{message}");
        eprintln!("voidlith {message}");
        self.errors.push_tagged(FILE_TAG, message);
    }

    /// Names the file put in that no `tune` call has asked for.
    #[doc(hidden)]
    pub fn unused_tune(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().filter(|e| !e.claimed).map(|e| e.name)
    }

    /// Reads and applies a tuning file (`Ctx::load_tuning`).
    #[doc(hidden)]
    pub fn load_file(&mut self, path: &Path, gfx: &mut Renderer, weather_on: bool) {
        let mut file = TuningFile {
            path: path.to_path_buf(),
            stamp: stamp(path),
            last: Map::new(),
            baseline: Box::new(gfx.settings.clone()),
            frames: 0,
            unknown: Vec::new(),
            reported_unclaimed: false,
        };
        match read_object(path) {
            Ok(new) => self.apply_file(&mut file, new, false, gfx, weather_on),
            Err(e) => self.file_message(e),
        }
        self.file = Some(file);
    }

    /// Reports unclaimed `tune` keys once, `POLL_FRAMES` displayed frames after the file was
    /// loaded. Performs no filesystem calls and allocates nothing once reported (or with no file).
    #[doc(hidden)]
    pub fn check_unclaimed(&mut self) {
        let Some(file) = &mut self.file else { return };
        if file.reported_unclaimed {
            return;
        }
        file.frames += 1;
        if file.frames < POLL_FRAMES {
            return;
        }
        file.reported_unclaimed = true;
        let message = {
            let mut unused = self.unused_tune();
            unused.next().map(|first| names_message(1 + unused.count(), first, "no tune call asks for"))
        };
        if let Some(message) = message {
            self.file_message(message);
        }
    }

    /// Re-reads and applies changed keys if the loaded tuning file's `(mtime, len)` stamp changed.
    /// Called by `HotReload`. Returns `true` when a changed file was read and applied.
    #[doc(hidden)]
    pub fn reload_file(&mut self, gfx: &mut Renderer, weather_on: bool) -> bool {
        let Some(file) = &self.file else { return false };
        let now = stamp(&file.path);
        if now == file.stamp {
            return false;
        }
        let mut file = self.file.take().expect("checked above");
        file.stamp = now;
        let ok = match read_object(&file.path) {
            Ok(new) => {
                self.apply_file(&mut file, new, true, gfx, weather_on);
                true
            }
            Err(e) => {
                self.file_message(e);
                false
            }
        };
        self.file = Some(file);
        ok
    }

    /// Applies `new`; with `changed_only`, just the names whose values differ from the file as
    /// it was last read, so a value tuned in the panel since stays.
    fn apply_file(&mut self, file: &mut TuningFile, new: Map<String, Value>, changed_only: bool, gfx: &mut Renderer, weather_on: bool) {
        self.errors.clear_tag(FILE_TAG);
        let mut problems = Vec::new();
        let empty = Map::new();
        let before = |name: &str| changed_only.then(|| section(&file.last, name).unwrap_or(&empty));
        match new.get("settings") {
            None => file.unknown.clear(),
            Some(Value::Object(obj)) => {
                let mut apply = ApplyFile { obj, since: before("settings"), problems: &mut problems };
                visit_settings(&mut gfx.settings, &mut world(weather_on), &mut apply);
                let known = known_keys(&file.baseline);
                file.unknown = obj.keys().filter(|k| !known.contains(k)).cloned().collect();
                if let Some(first) = file.unknown.first() {
                    problems.push(names_message(file.unknown.len(), first, "no setting is named"));
                }
            }
            Some(other) => problems.push(format!("settings should be an object, not {}", json_kind(other))),
        }
        match new.get("tune") {
            None => {}
            Some(Value::Object(obj)) => {
                let before = before("tune");
                for (name, j) in obj {
                    if before.is_some_and(|b| b.get(name) == Some(j)) {
                        continue;
                    }
                    if let Err(e) = self.put(name, j) {
                        problems.push(e);
                    }
                }
            }
            Some(other) => problems.push(format!("tune should be an object, not {}", json_kind(other))),
        }
        for problem in problems {
            self.file_message(problem);
        }
        file.last = new;
    }

    /// Puts a value from the file in the table: into a registered entry, as its kind, or as a
    /// new unclaimed one that the game's first call for the name keeps.
    fn put(&mut self, name: &str, j: &Value) -> Result<(), String> {
        let found = self.by_name.get(name).map(|&i| i as usize);
        let claimed = found.filter(|&i| self.entries[i].claimed);
        let value = match claimed.map(|i| self.entries[i].value) {
            Some(TuneValue::Number(_)) => parse_number(j).map(TuneValue::Number).ok_or("a number"),
            Some(TuneValue::Switch(_)) => j.as_bool().map(TuneValue::Switch).ok_or("true or false"),
            Some(TuneValue::Color(_)) => parse_color(j).map(TuneValue::Color).ok_or("a colour like #ff8800"),
            None => parse_number(j)
                .map(TuneValue::Number)
                .or_else(|| j.as_bool().map(TuneValue::Switch))
                .or_else(|| parse_color(j).map(TuneValue::Color))
                .ok_or("a number, true or false, or a colour like #ff8800"),
        }
        .map_err(|want| format!("{name} should be {want}, not {}", json_kind(j)))?;
        match (found, claimed) {
            (Some(i), Some(_)) => {
                let e = &mut self.entries[i];
                let kept = value.clamped(e.range);
                if kept != value {
                    let message = format!("{name} is {}, outside its range; it is {}", tune_to(value), tune_to(kept));
                    self.file_message(message);
                }
                let e = &mut self.entries[i];
                if e.value != kept {
                    e.value = kept;
                    self.changed();
                }
            }
            (Some(i), None) => {
                let e = &mut self.entries[i];
                (e.value, e.default) = (value, value);
                self.changed();
            }
            (None, _) => {
                if self.entries.len() == super::MAX_TUNED {
                    return Err(format!("no room for {name}, {} values are tuned already", super::MAX_TUNED));
                }
                self.push_entry(name, value, value, (0.0, 1.0), false);
                self.changed();
            }
        }
        Ok(())
    }
}

#[cfg(feature = "debug-overlay")]
impl Tuning {
    #[doc(hidden)]
    pub fn file_name(&self) -> Option<&str> {
        self.file.as_ref()?.path.file_name()?.to_str()
    }

    /// Names in the loaded file that nothing claimed: settings no build has, and tuned values no
    /// call asked for.
    #[doc(hidden)]
    pub fn unused_names(&self) -> impl Iterator<Item = &str> {
        self.file.iter().flat_map(|f| f.unknown.iter().map(String::as_str)).chain(self.unused_tune())
    }

    /// Writes what differs from the code's values into the file the game loaded, as `merge_save`
    /// does, reading the file afresh first. The new file is made beside it and renamed over it, and
    /// its stamp is taken, so that the save does not come back as a change.
    #[doc(hidden)]
    pub fn save(&mut self, settings: &Settings, weather_on: bool) -> Result<PathBuf, String> {
        let file = self.file.as_ref().ok_or("no tuning file was loaded")?;
        let old = Value::Object(read_object(&file.path)?);
        let baseline = collect(&file.baseline, weather_on);
        let left_out = |key: &str| self.unsaved.iter().any(|u| key.strip_prefix(u).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')));
        let mut rows: Vec<Row> = collect(settings, weather_on)
            .into_iter()
            .filter(|(key, _)| !left_out(key))
            .map(|(key, value)| {
                let default = baseline.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone());
                Row { section: "settings", key, value, default }
            })
            .collect();
        rows.extend(
            self.entries.iter().filter(|e| e.claimed).map(|e| Row { section: "tune", key: e.name.to_string(), value: tune_to(e.value), default: Some(tune_to(e.default)) }),
        );
        let Value::Object(merged) = merge_save(old, &rows) else { unreachable!("merge_save returns an object") };
        let path = file.path.clone();
        let mut text = serde_json::to_string_pretty(&merged).map_err(|e| e.to_string())?;
        text.push('\n');
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let mut temp = path.clone().into_os_string();
        temp.push(".tmp");
        let temp = PathBuf::from(temp);
        std::fs::write(&temp, text).map_err(|e| format!("{}: {e}", temp.display()))?;
        std::fs::rename(&temp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(file) = &mut self.file {
            (file.stamp, file.last) = (stamp(&path), merged);
        }
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_names_the_cli_checks_are_the_names_the_renderer_reports_against() {
        use voidlith_sim::setting_names::{CYCLE_SETTING_NAMES, SETTING_NAMES};
        assert_eq!(known_keys(&Settings::default()), SETTING_NAMES);
        let mut cycled = Settings::default();
        cycled.cycles = vec![crate::cycles::Cycle::new(0, 1.0); crate::cycles::MAX_CYCLES];
        let with_cycles = known_keys(&cycled);
        let cycle_names: Vec<&str> = CYCLE_SETTING_NAMES.iter().flatten().copied().collect();
        assert_eq!(with_cycles.iter().filter(|k| k.starts_with("cycle")).collect::<Vec<_>>(), cycle_names);
        assert_eq!(with_cycles.len(), SETTING_NAMES.len() + cycle_names.len());
    }

    #[test]
    fn apply_file_and_setting_descriptors_agree_on_every_key_and_kind() {
        use voidlith_sim::setting_names::{all_settings, setting};

        #[derive(Debug, PartialEq, Eq)]
        enum VisitedKind {
            Number,
            Whole,
            Switch,
            Color,
            Choice(Vec<String>),
        }

        struct CollectKinds(Vec<(String, VisitedKind)>);

        impl Visitor for CollectKinds {
            fn group(&mut self, label: &str, contents: &mut dyn FnMut(&mut dyn Visitor)) {
                if saved_group(label) {
                    contents(self);
                }
            }
            fn state_group(&mut self, _: &str, _: &mut dyn FnMut(&mut dyn Visitor)) {}
            fn number(&mut self, key: &str, _: &mut f32, _: RangeInclusive<f32>) {
                self.0.push((key.to_string(), VisitedKind::Number));
            }
            fn free(&mut self, key: &str, _: &mut f32, _: f32) {
                self.0.push((key.to_string(), VisitedKind::Number));
            }
            fn whole(&mut self, key: &str, _: &mut u32, _: RangeInclusive<u32>) {
                self.0.push((key.to_string(), VisitedKind::Whole));
            }
            fn switch(&mut self, key: &str, _: &mut bool) {
                self.0.push((key.to_string(), VisitedKind::Switch));
            }
            fn color(&mut self, key: &str, _: &mut Color) {
                self.0.push((key.to_string(), VisitedKind::Color));
            }
            fn choice(&mut self, key: &str, _: &mut usize, names: &[&str]) {
                self.0.push((key.to_string(), VisitedKind::Choice(names.iter().map(|s| (*s).to_string()).collect())));
            }
            fn show(&mut self, _: &str, _: fmt::Arguments) {}
        }

        let mut all = Settings::default();
        all.gi = Gi::radiance_cascades();
        all.fluid = Some(FluidSettings::default());
        all.ambient_bottom = Some(all.ambient);
        all.cycles = vec![crate::cycles::Cycle::new(0, 1.0); crate::cycles::MAX_CYCLES];

        let mut visited = CollectKinds(Vec::new());
        visit_settings(&mut all.clone(), &mut world(false), &mut visited);

        // 1. Every visited key matches its descriptor in voidlith_sim::setting_names.
        let mut expected_count = 0;
        for (key, vkind) in &visited.0 {
            expected_count += 1;
            let desc = setting(key).unwrap_or_else(|| panic!("setting_names is missing visited key '{key}'"));
            let dkind = match desc.kind {
                SettingKind::Number => VisitedKind::Number,
                SettingKind::Whole => VisitedKind::Whole,
                SettingKind::Switch => VisitedKind::Switch,
                SettingKind::Color => VisitedKind::Color,
                SettingKind::Choice(choices) => VisitedKind::Choice(choices.iter().map(|s| (*s).to_string()).collect()),
            };
            assert_eq!(*vkind, dkind, "SettingKind mismatch for '{key}'");
        }
        assert_eq!(expected_count, all_settings().count());

        // 2. For every descriptor, ApplyFile and check (desc.validate) agree on valid and invalid inputs.
        for desc in all_settings() {
            let (valid, invalid) = match desc.kind {
                SettingKind::Number => (json!(1.0), json!("potato")),
                SettingKind::Whole => (json!(8), json!("potato")),
                SettingKind::Switch => (json!(true), json!("potato")),
                SettingKind::Color => (json!("#406080"), json!("#xyz")),
                SettingKind::Choice(choices) => (json!(choices[choices.len() - 1]), json!("bogus")),
            };

            // Valid value: both accept without problems (note: some numbers have min > 1.0, so pick an in-range value via CollectValues).
            let mut valid_map = Map::new();
            let baseline_val = collect(&all, false).into_iter().find(|(k, _)| k == desc.name).unwrap().1;
            let test_valid = if desc.kind == SettingKind::Number || desc.kind == SettingKind::Whole { baseline_val } else { valid };
            assert!(desc.validate(&test_valid).is_ok(), "check rejected valid {}={test_valid}", desc.name);
            valid_map.insert(desc.name.to_string(), test_valid);
            let mut problems = Vec::new();
            let mut s = all.clone();
            let mut apply = ApplyFile { obj: &valid_map, since: None, problems: &mut problems };
            visit_settings(&mut s, &mut world(false), &mut apply);
            assert!(problems.is_empty(), "ApplyFile rejected valid {}: {problems:?}", desc.name);

            // Invalid value: both reject with the exact same error message.
            let check_err = desc.validate(&invalid).expect_err(&format!("check must reject invalid {}={invalid}", desc.name));
            let mut invalid_map = Map::new();
            invalid_map.insert(desc.name.to_string(), invalid);
            let mut problems = Vec::new();
            let mut s = all.clone();
            let mut apply = ApplyFile { obj: &invalid_map, since: None, problems: &mut problems };
            visit_settings(&mut s, &mut world(false), &mut apply);
            assert_eq!(problems, vec![check_err], "ApplyFile and check disagreed on invalid {}", desc.name);
        }
    }

    #[cfg(feature = "debug-overlay")]
    fn row(section: &'static str, key: &str, value: Value, default: Option<Value>) -> Row {
        Row { section, key: key.to_string(), value, default }
    }

    #[cfg(feature = "debug-overlay")]
    #[test]
    fn a_save_keeps_unknown_names_and_their_order_and_appends_new_ones() {
        let old = json!({ "zzz": 1, "settings": { "other_build": true, "bloom": 0.5, "dither": 0.2 }, "tune": { "mine": 3 }, "note": "kept" });
        let rows = [
            row("settings", "bloom", json!(0.8), Some(json!(0.5))),
            row("settings", "dither", json!(0.1), Some(json!(0.1))),
            row("settings", "gust", json!(0.3), Some(json!(0.2))),
            row("tune", "lamp.radius", json!(64.0), Some(json!(48.0))),
        ];
        let new = merge_save(old, &rows);
        assert_eq!(
            serde_json::to_string(&new).unwrap(),
            r#"{"zzz":1,"settings":{"other_build":true,"bloom":0.8,"gust":0.3},"tune":{"mine":3,"lamp.radius":64.0},"note":"kept"}"#,
            "bloom changed in place, dither equal to its default removed, gust and lamp.radius at the end"
        );
    }

    #[cfg(feature = "debug-overlay")]
    #[test]
    fn a_value_with_no_default_is_always_written_and_a_missing_section_is_made_only_when_needed() {
        let new = merge_save(json!({}), &[row("settings", "fluid.half", json!(true), None), row("tune", "x", json!(1.0), Some(json!(1.0)))]);
        assert_eq!(new, json!({ "settings": { "fluid.half": true } }), "no tune section for a value that is its default");
        let new = merge_save(json!([1, 2]), &[row("tune", "x", json!(2.0), Some(json!(1.0)))]);
        assert_eq!(new, json!({ "tune": { "x": 2.0 } }), "a file that was not an object starts again");
    }

    #[test]
    fn every_f32_reads_back_as_itself_from_its_shortest_decimal() {
        let mut bits = 0x9e37_79b9u32;
        let mut checked = 0;
        for i in 0..400_000u32 {
            bits = bits.wrapping_mul(1_664_525).wrapping_add(1_013_904_223) ^ i;
            let v = f32::from_bits(bits);
            if !v.is_finite() {
                continue;
            }
            let text = serde_json::to_string(&number_to(v)).unwrap();
            let back = parse_number(&serde_json::from_str(&text).unwrap()).unwrap();
            assert_eq!(back.to_bits(), v.to_bits(), "{v} was written as {text}");
            checked += 1;
        }
        assert!(checked > 390_000);
        assert_eq!(serde_json::to_string(&number_to(0.6)).unwrap(), "0.6");
        assert_eq!(serde_json::to_string(&number_to(0.1 + 0.2)).unwrap(), "0.3");
    }

    #[test]
    fn colours_are_srgb_bytes_and_read_back_exactly() {
        for rgb in [[0, 0, 0], [255, 210, 138], [1, 2, 3], [64, 64, 76]] {
            let c = Color::rgb8(rgb[0], rgb[1], rgb[2]);
            assert_eq!(parse_color(&color_to(c)).unwrap().to_rgb8(), rgb);
        }
        assert_eq!(color_to(Color::rgb8(255, 210, 138)), json!("#ffd28a"));
        assert!(parse_color(&json!("ffd28a")).is_none() && parse_color(&json!("#ffd28")).is_none() && parse_color(&json!(5)).is_none());
    }

    #[test]
    fn applying_a_file_sets_each_kind_and_reports_the_rest() {
        let mut s = Settings::default();
        let file = json!({ "bloom": 0.8, "ambient": "#40404c", "gi": "radiance_cascades", "gi.cascades": 5, "fluid": true, "dither": "high", "gi.strength": 99.0, "scaling": "fit" });
        let mut problems = Vec::new();
        let mut apply = ApplyFile { obj: file.as_object().unwrap(), since: None, problems: &mut problems };
        visit_settings(&mut s, &mut world(false), &mut apply);
        assert_eq!((s.bloom, s.ambient.to_rgb8()), (0.8, [0x40, 0x40, 0x4c]));
        assert!(matches!(s.gi, Gi::RadianceCascades { cascades: 5, strength, .. } if strength == 10.0), "{:?}", s.gi);
        assert!(s.fluid.is_some());
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().any(|p| p.starts_with("dither should be a number, not text")), "{problems:?}");
        assert!(problems.iter().any(|p| p.starts_with("gi.strength is 99, outside")), "{problems:?}");
        let known = known_keys(&Settings::default());
        for key in [
            "gi.cascades",
            "fluid.look.hot",
            "ambient_bottom",
            "bloom",
            "gust",
            "dither_pattern",
            "dither_anchor",
            "ao_strength",
            "ao_radius",
            "ao_bias.x",
            "ao_bias.y",
            "screen_filters.crt_scanlines",
            "screen_filters.crt_mask",
            "screen_filters.crt_curvature",
            "screen_filters.chromatic_aberration",
            "screen_filters.vignette",
            "screen_filters.affect_ui",
            "feedback.decay",
            "feedback.zoom",
            "feedback.center.x",
            "feedback.center.y",
            "feedback.offset.x",
            "feedback.offset.y",
            "feedback.threshold",
            "feedback.tint",
            "feedback.world_locked",
            "feedback.blend",
            "clean_rotation",
            "fog.enabled",
            "fog.unexplored_color",
            "fog.explored_tint",
            "fog.explored_desaturate",
            "fog.penetration",
            "fog.soft_edge",
        ] {
            assert!(known.iter().any(|k| k == key), "{key} is known");
        }
        for key in ["scaling", "weather", "wind", "debug_speed"] {
            assert!(!known.iter().any(|k| k == key), "{key} is not in the file");
        }
    }

    #[test]
    fn a_changed_only_apply_leaves_a_value_the_edit_did_not_touch() {
        let mut s = Settings::default();
        s.bloom = 3.0;
        let old = json!({ "bloom": 0.8, "dither": 0.2 });
        let new = json!({ "bloom": 0.8, "dither": 0.4 });
        let mut problems = Vec::new();
        let mut apply = ApplyFile { obj: new.as_object().unwrap(), since: old.as_object(), problems: &mut problems };
        visit_settings(&mut s, &mut world(false), &mut apply);
        assert_eq!((s.bloom, s.dither), (3.0, 0.4), "bloom stays as it was tuned; dither is the edit");
    }

    #[cfg(feature = "sim-weather")]
    #[test]
    fn tuning_edits_modify_untinted_settings_and_effective_sky_tracks_them() {
        use crate::weather_look::{WeatherLook, effective_sky};
        use voidlith_sim::weather::Readings;

        let mut s = Settings::default();
        s.ambient = Color::rgb8(0x80, 0x80, 0x80);
        s.sky_top = Color::rgb8(0x40, 0x60, 0xc0);
        s.sky_bottom = Color::rgb8(0xa0, 0xb0, 0xc0);
        let mut look = WeatherLook::default();
        look.cover_tint = Color::linear(0.5, 0.5, 0.5);
        let cloudy = Readings { cover: 1.0, ..Default::default() };

        // Reading effective_sky under weather never alters Settings.
        let before = effective_sky(&s, &look, Some(&cloudy), None, 0.0);
        assert_ne!(before[0], s.ambient);
        assert_eq!(s.ambient.to_rgb8(), [0x80, 0x80, 0x80]);

        // A tuning edit updates Settings directly while weather is on; collecting for save
        // reads back the untinted edited colours and effective_sky immediately tints them.
        let edit = json!({ "ambient": "#406080", "sky_top": "#204080", "sky_bottom": "#6080a0" });
        let mut problems = Vec::new();
        let mut apply = ApplyFile { obj: edit.as_object().unwrap(), since: None, problems: &mut problems };
        visit_settings(&mut s, &mut world(true), &mut apply);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(s.ambient.to_rgb8(), [0x40, 0x60, 0x80]);
        assert_eq!(s.sky_top.to_rgb8(), [0x20, 0x40, 0x80]);
        assert_eq!(s.sky_bottom.to_rgb8(), [0x60, 0x80, 0xa0]);

        let saved = collect(&s, true);
        let lookup = |k: &str| saved.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        assert_eq!(lookup("ambient"), Some(json!("#406080")));
        assert_eq!(lookup("sky_top"), Some(json!("#204080")));
        assert_eq!(lookup("sky_bottom"), Some(json!("#6080a0")));

        let after = effective_sky(&s, &look, Some(&cloudy), None, 0.0);
        assert!((after[0].r - s.ambient.r * 0.5).abs() < 1e-5);
        assert!((after[1].b - s.sky_top.b * 0.5).abs() < 1e-5);
        assert!((after[2].g - s.sky_bottom.g * 0.5).abs() < 1e-5);
    }
}
