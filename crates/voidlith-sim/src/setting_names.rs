//! Typed descriptors and pure-CPU validation for every engine `settings` key in a tuning
//! file (SPEC.md section 18.4, ADR-0013).
//!
//! Both `voidlith-gfx`'s runtime `ApplyFile` loader and `voidlith-cli`'s offline
//! `voidlith check` validate against this single descriptor table.

#[cfg(any(test, feature = "tuning"))]
use crate::color::Color;
#[cfg(any(test, feature = "tuning"))]
use serde_json::{Map, Value};
use std::borrow::Cow;

/// The value kind a tuning-file `settings` entry expects.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SettingKind {
    /// Any finite JSON number (`f32`).
    Number,
    /// A non-negative integer fitting in `u32`.
    Whole,
    /// A JSON boolean (`true` or `false`).
    Switch,
    /// An sRGB hex colour string `"#RRGGBB"`.
    Color,
    /// One of the listed choice strings.
    Choice(&'static [&'static str]),
}

impl SettingKind {
    /// Human-readable description of the expected value kind for diagnostics.
    pub fn expected(self) -> Cow<'static, str> {
        match self {
            SettingKind::Number => Cow::Borrowed("a number"),
            SettingKind::Whole => Cow::Borrowed("a whole number"),
            SettingKind::Switch => Cow::Borrowed("true or false"),
            SettingKind::Color => Cow::Borrowed("a colour like #ff8800"),
            SettingKind::Choice(choices) => Cow::Owned(format!("one of {}", choices.join(", "))),
        }
    }

    /// Parses and validates a JSON value against this kind for `key`.
    #[cfg(any(test, feature = "tuning"))]
    pub fn parse(self, key: &str, v: &Value) -> Result<SettingValue, String> {
        match self {
            SettingKind::Number => parse_number(v)
                .map(SettingValue::Number)
                .ok_or_else(|| format!("{key} should be {}, not {}", self.expected(), json_kind(v))),
            SettingKind::Whole => parse_whole(v)
                .map(SettingValue::Whole)
                .ok_or_else(|| format!("{key} should be {}, not {}", self.expected(), json_kind(v))),
            SettingKind::Switch => v
                .as_bool()
                .map(SettingValue::Switch)
                .ok_or_else(|| format!("{key} should be {}, not {}", self.expected(), json_kind(v))),
            SettingKind::Color => parse_color(v).map(SettingValue::Color).ok_or_else(|| {
                if let Some(s) = v.as_str() {
                    format!("{key} should be {}, not '{s}'", self.expected())
                } else {
                    format!("{key} should be {}, not {}", self.expected(), json_kind(v))
                }
            }),
            SettingKind::Choice(choices) => v
                .as_str()
                .and_then(|s| choices.iter().position(|c| *c == s))
                .map(SettingValue::Choice)
                .ok_or_else(|| {
                    if let Some(s) = v.as_str() {
                        format!("{key} should be {}, not '{s}'", self.expected())
                    } else {
                        format!("{key} should be {}, not {}", self.expected(), json_kind(v))
                    }
                }),
        }
    }
}

/// A parsed tuning-file setting value returned by `SettingKind::parse`.
#[cfg(any(test, feature = "tuning"))]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum SettingValue {
    Number(f32),
    Whole(u32),
    Switch(bool),
    Color(Color),
    Choice(usize),
}

/// Canonical schema descriptor for one engine `settings` key.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SettingDescriptor {
    pub name: &'static str,
    pub kind: SettingKind,
}

impl SettingDescriptor {
    /// Validates a JSON value against this descriptor's `SettingKind`.
    #[cfg(any(test, feature = "tuning"))]
    pub fn validate(self, v: &Value) -> Result<(), String> {
        self.kind.parse(self.name, v).map(|_| ())
    }
}

pub const GI_CHOICES: &[&str] = &["off", "radiance_cascades"];
pub const DITHER_PATTERN_CHOICES: &[&str] = &["bayer2", "bayer4", "bayer8", "blue_noise", "custom"];
pub const DITHER_ANCHOR_CHOICES: &[&str] = &["world", "screen"];
pub const FEEDBACK_BLEND_CHOICES: &[&str] = &["max", "mix", "add"];
pub const DEFAULT_FILTER_CHOICES: &[&str] = &["linear", "nearest"];

macro_rules! declare_settings {
    ($(($name:literal, $kind:expr)),* $(,)?) => {
        /// Every `settings` descriptor, with every optional part (global illumination, fluid,
        /// the ambient gradient) switched on, in the order the tuning panel shows them. A
        /// game's colour cycles have more, `CYCLE_SETTINGS`, as many as the game has cycles.
        pub const SETTINGS: &[SettingDescriptor] = &[
            $(SettingDescriptor { name: $name, kind: $kind }),*
        ];

        /// Every `settings` name, with every optional part (global illumination, fluid, the
        /// ambient gradient) switched on, in the order the tuning panel shows them. A game's
        /// colour cycles have more, `CYCLE_SETTING_NAMES`, as many as the game has cycles.
        pub const SETTING_NAMES: &[&str] = &[$($name),*];
    };
}

declare_settings!(
    ("lighting", SettingKind::Switch),
    ("ambient", SettingKind::Color),
    ("ambient_gradient", SettingKind::Switch),
    ("ambient_bottom", SettingKind::Color),
    ("sky_top", SettingKind::Color),
    ("sky_bottom", SettingKind::Color),
    ("emissive_scale", SettingKind::Number),
    ("light_bands", SettingKind::Number),
    ("penetration", SettingKind::Number),
    ("ramp_lighting", SettingKind::Number),
    ("specular_strength", SettingKind::Number),
    ("specular_shininess", SettingKind::Number),
    ("rim_strength", SettingKind::Number),
    ("wet_gloss", SettingKind::Number),
    ("ao_strength", SettingKind::Number),
    ("ao_radius", SettingKind::Number),
    ("ao_bias.x", SettingKind::Number),
    ("ao_bias.y", SettingKind::Number),
    ("reduce_flashes", SettingKind::Switch),
    ("gi", SettingKind::Choice(GI_CHOICES)),
    ("gi.cascades", SettingKind::Whole),
    ("gi.interval", SettingKind::Number),
    ("gi.strength", SettingKind::Number),
    ("gi.bounce", SettingKind::Number),
    ("bloom", SettingKind::Number),
    ("bloom_threshold", SettingKind::Number),
    ("trail_ticks", SettingKind::Number),
    ("dither", SettingKind::Number),
    ("dither_bias", SettingKind::Number),
    ("dither_hold", SettingKind::Number),
    ("dither_pattern", SettingKind::Choice(DITHER_PATTERN_CHOICES)),
    ("dither_anchor", SettingKind::Choice(DITHER_ANCHOR_CHOICES)),
    ("gust", SettingKind::Number),
    ("gust_length", SettingKind::Number),
    ("gust_speed", SettingKind::Number),
    ("fluid", SettingKind::Switch),
    ("fluid.half", SettingKind::Switch),
    ("fluid.iterations", SettingKind::Whole),
    ("fluid.buoyancy", SettingKind::Number),
    ("fluid.keep_dye", SettingKind::Number),
    ("fluid.keep_velocity", SettingKind::Number),
    ("fluid.wind", SettingKind::Number),
    ("fluid.liquid_push", SettingKind::Number),
    ("fluid.look.thin", SettingKind::Color),
    ("fluid.look.thick", SettingKind::Color),
    ("fluid.look.warm", SettingKind::Color),
    ("fluid.look.hot", SettingKind::Color),
    ("fluid.look.opacity", SettingKind::Number),
    ("fluid.look.glow", SettingKind::Number),
    ("fluid.look.lit", SettingKind::Switch),
    ("fluid.look.gi_emit", SettingKind::Number),
    ("fluid.look.smoke_occlude", SettingKind::Number),
    ("volumetrics.enabled", SettingKind::Switch),
    ("volumetrics.steps", SettingKind::Whole),
    ("volumetrics.density", SettingKind::Number),
    ("volumetrics.dust_strength", SettingKind::Number),
    ("volumetrics.dust_scale", SettingKind::Number),
    ("volumetrics.dust_speed", SettingKind::Number),
    ("volumetrics.bands", SettingKind::Whole),
    ("volumetrics.sun", SettingKind::Number),
    ("volumetrics.moon", SettingKind::Number),
    ("screen_filters.crt_scanlines", SettingKind::Number),
    ("screen_filters.crt_mask", SettingKind::Number),
    ("screen_filters.crt_curvature", SettingKind::Number),
    ("screen_filters.chromatic_aberration", SettingKind::Number),
    ("screen_filters.vignette", SettingKind::Number),
    ("screen_filters.affect_ui", SettingKind::Switch),
    ("feedback.decay", SettingKind::Number),
    ("feedback.zoom", SettingKind::Number),
    ("feedback.center.x", SettingKind::Number),
    ("feedback.center.y", SettingKind::Number),
    ("feedback.offset.x", SettingKind::Number),
    ("feedback.offset.y", SettingKind::Number),
    ("feedback.threshold", SettingKind::Number),
    ("feedback.tint", SettingKind::Color),
    ("feedback.world_locked", SettingKind::Switch),
    ("feedback.blend", SettingKind::Choice(FEEDBACK_BLEND_CHOICES)),
    ("pixel_snap", SettingKind::Switch),
    ("default_filter", SettingKind::Choice(DEFAULT_FILTER_CHOICES)),
    ("clean_rotation", SettingKind::Switch),
    ("fog.enabled", SettingKind::Switch),
    ("fog.unexplored_color", SettingKind::Color),
    ("fog.explored_tint", SettingKind::Color),
    ("fog.explored_desaturate", SettingKind::Number),
    ("fog.penetration", SettingKind::Number),
    ("fog.soft_edge", SettingKind::Number),
    ("liquid_waves", SettingKind::Number),
);

macro_rules! cycle_settings {
    ($($i:literal),*) => {
        pub const CYCLE_SETTINGS: [[SettingDescriptor; 4]; 8] = [
            $([
                SettingDescriptor { name: concat!("cycle", $i, ".ramp"), kind: SettingKind::Whole },
                SettingDescriptor { name: concat!("cycle", $i, ".speed"), kind: SettingKind::Number },
                SettingDescriptor { name: concat!("cycle", $i, ".reverse"), kind: SettingKind::Switch },
                SettingDescriptor { name: concat!("cycle", $i, ".blend"), kind: SettingKind::Switch },
            ]),*
        ];

        pub const CYCLE_SETTING_NAMES: [[&str; 4]; 8] = [
            $([
                concat!("cycle", $i, ".ramp"),
                concat!("cycle", $i, ".speed"),
                concat!("cycle", $i, ".reverse"),
                concat!("cycle", $i, ".blend"),
            ]),*
        ];
    };
}

cycle_settings!(0, 1, 2, 3, 4, 5, 6, 7);

/// Iterates over every engine setting descriptor, including all eight colour cycles.
pub fn all_settings() -> impl Iterator<Item = SettingDescriptor> {
    SETTINGS.iter().copied().chain(CYCLE_SETTINGS.iter().flatten().copied())
}

/// Looks up the descriptor for `name` under `settings`. A cycle's name matches any of the
/// eight cycles.
pub fn setting(name: &str) -> Option<SettingDescriptor> {
    all_settings().find(|d| d.name == name)
}

/// Whether the engine claims `name` under `settings`. A cycle's name counts for any of the
/// eight cycles.
pub fn is_setting_name(name: &str) -> bool {
    setting(name).is_some()
}

/// Parses an sRGB hex colour string `"#RRGGBB"` into its packed `0xRRGGBB` value.
pub fn parse_hex_color(s: &str) -> Option<u32> {
    let hex = s.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

/// Whether `s` is a valid `"#RRGGBB"` hex colour string.
pub fn is_hex_color(s: &str) -> bool {
    parse_hex_color(s).is_some()
}

/// Suggests the closest known setting name within Levenshtein edit distance 2.
pub fn suggest_setting(name: &str) -> Option<&'static str> {
    let (distance, near) = all_settings().map(|d| (edit_distance(name, d.name), d.name)).min()?;
    (distance <= 2).then_some(near)
}

/// Formats an unknown setting error message, suggesting the nearest valid key when close.
pub fn unknown_setting_message(name: &str) -> String {
    match suggest_setting(name) {
        Some(near) => format!("settings.{name}: no setting is named '{name}'; did you mean '{near}'?"),
        None => format!("settings.{name}: no setting is named '{name}'; the names are the engine's settings, listed in skills/voidlith/references/tuning.md"),
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = (diagonal + usize::from(ca != *cb)).min(up + 1).min(row[j] + 1);
            diagonal = up;
        }
    }
    row[b.len()]
}

/// Human-readable name for a JSON value's kind, shared by runtime tuning and `voidlith check`.
#[cfg(any(test, feature = "tuning"))]
pub fn json_kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// Parses a finite `f32` from a JSON number.
#[cfg(any(test, feature = "tuning"))]
pub fn parse_number(v: &Value) -> Option<f32> {
    v.as_f64().map(|x| x as f32).filter(|x| x.is_finite())
}

/// Parses a non-negative integer fitting in `u32` from a JSON number.
#[cfg(any(test, feature = "tuning"))]
pub fn parse_whole(v: &Value) -> Option<u32> {
    v.as_u64().and_then(|x| u32::try_from(x).ok())
}

/// Parses an sRGB `#RRGGBB` `Color` from a JSON string.
#[cfg(any(test, feature = "tuning"))]
pub fn parse_color(v: &Value) -> Option<Color> {
    v.as_str().and_then(parse_hex_color).map(Color::hex)
}

/// Validates every entry in a tuning file's `settings` object against `SETTINGS` / `CYCLE_SETTINGS`.
#[cfg(any(test, feature = "tuning"))]
pub fn validate_settings_map(map: &Map<String, Value>) -> Vec<String> {
    let mut problems = Vec::new();
    for (k, v) in map {
        let Some(desc) = setting(k) else {
            problems.push(unknown_setting_message(k));
            continue;
        };
        if let Err(err) = desc.validate(v) {
            problems.push(format!("settings.{err}"));
        }
    }
    problems
}

/// Validates a full tuning JSON document (`settings` and `tune` sections).
#[cfg(any(test, feature = "tuning"))]
pub fn validate_tuning_value(val: &Value) -> Result<(), String> {
    let obj = val.as_object().ok_or("tuning file top-level value must be a JSON object")?;
    let mut problems = Vec::new();

    if let Some(settings) = obj.get("settings") {
        match settings.as_object() {
            Some(map) => problems.extend(validate_settings_map(map)),
            None => problems.push(format!("settings should be an object, not {}", json_kind(settings))),
        }
    }
    if let Some(tune) = obj.get("tune") {
        match tune.as_object() {
            Some(map) => {
                for (k, v) in map {
                    let valid = parse_number(v).is_some() || v.is_boolean() || parse_color(v).is_some();
                    if !valid {
                        problems.push(format!("tune.{k} should be a number, true or false, or a colour like #ff8800, not {}", json_kind(v)));
                    }
                }
            }
            None => problems.push(format!("tune should be an object, not {}", json_kind(tune))),
        }
    }

    if problems.is_empty() { Ok(()) } else { Err(problems.join("; ")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid_sample(kind: SettingKind) -> serde_json::Value {
        match kind {
            SettingKind::Number => json!(0.5),
            SettingKind::Whole => json!(2),
            SettingKind::Switch => json!(true),
            SettingKind::Color => json!("#ff8800"),
            SettingKind::Choice(choices) => json!(choices[0]),
        }
    }

    #[test]
    fn every_setting_descriptor_accepts_valid_values_and_rejects_wrong_kinds() {
        let mut count = 0;
        for desc in all_settings() {
            count += 1;
            assert_eq!(setting(desc.name), Some(desc));
            assert!(is_setting_name(desc.name));
            assert!(
                desc.validate(&valid_sample(desc.kind)).is_ok(),
                "{} should accept {:?}",
                desc.name,
                valid_sample(desc.kind)
            );
            match desc.kind {
                SettingKind::Number => {
                    assert!(desc.validate(&json!(1)).is_ok(), "{} should accept integer JSON numbers", desc.name);
                    assert!(desc.validate(&json!("potato")).is_err(), "{} must reject text", desc.name);
                    assert!(desc.validate(&json!(true)).is_err(), "{} must reject bool", desc.name);
                }
                SettingKind::Whole => {
                    assert!(desc.validate(&json!(-1)).is_err(), "{} must reject negative", desc.name);
                    assert!(desc.validate(&json!(1.5)).is_err(), "{} must reject float", desc.name);
                    assert!(desc.validate(&json!("3")).is_err(), "{} must reject text", desc.name);
                }
                SettingKind::Switch => {
                    assert!(desc.validate(&json!(false)).is_ok());
                    assert!(desc.validate(&json!(1)).is_err(), "{} must reject number", desc.name);
                    assert!(desc.validate(&json!("true")).is_err(), "{} must reject text", desc.name);
                }
                SettingKind::Color => {
                    assert!(desc.validate(&json!("#00aaff")).is_ok());
                    assert!(desc.validate(&json!("ff8800")).is_err(), "{} must require # prefix", desc.name);
                    assert!(desc.validate(&json!("#12345")).is_err(), "{} must require 6 hex digits", desc.name);
                    assert!(desc.validate(&json!("#gggggg")).is_err(), "{} must reject non-hex", desc.name);
                    assert!(desc.validate(&json!(0xff8800)).is_err(), "{} must reject numeric color", desc.name);
                }
                SettingKind::Choice(choices) => {
                    assert!(!choices.is_empty());
                    for c in choices {
                        assert!(desc.validate(&json!(c)).is_ok(), "{} should accept choice '{c}'", desc.name);
                    }
                    let err = desc.validate(&json!("bogus")).unwrap_err();
                    for c in choices {
                        assert!(err.contains(c), "error for {} should list allowed choice '{c}': {err}", desc.name);
                    }
                    assert!(desc.validate(&json!(0)).is_err(), "{} must reject number", desc.name);
                }
            }
        }
        assert_eq!(count, SETTING_NAMES.len() + CYCLE_SETTING_NAMES.len() * 4);
    }

    #[test]
    fn tuning_document_validation_rejects_potato_bloom_bogus_dither_and_typos() {
        let doc = json!({
            "settings": {
                "bloom": "potato",
                "dither_pattern": "bogus",
                "ambient": "#xyz",
                "gi.cascades": 2.5,
                "lighting": "yes",
                "lightnig": true
            },
            "tune": {
                "ok_num": 1.5,
                "ok_bool": false,
                "ok_color": "#112233",
                "bad_list": [1, 2]
            }
        });
        let err = validate_tuning_value(&doc).unwrap_err();
        assert!(err.contains("settings.bloom should be a number, not text"), "{err}");
        assert!(err.contains("settings.dither_pattern should be one of") && err.contains("bayer4") && err.contains("bogus"), "{err}");
        assert!(err.contains("settings.ambient should be a colour like #ff8800"), "{err}");
        assert!(err.contains("settings.gi.cascades should be a whole number"), "{err}");
        assert!(err.contains("settings.lighting should be true or false"), "{err}");
        assert!(err.contains("settings.lightnig") && err.contains("did you mean 'lighting'?"), "{err}");
        assert!(err.contains("tune.bad_list should be a number, true or false, or a colour like #ff8800"), "{err}");
    }
}
