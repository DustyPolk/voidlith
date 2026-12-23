//! Pure-CPU regression tests verifying that portable agent skills under `skills/`
//! accurately document live engine defaults (`Config`, `GfxConfig`, `Settings`, `Camera`, etc.).
//! Prevents silent doc/default drift.

use glam::Vec2;
use voidlith::engine::Config;
use voidlith::gfx::volumetrics::VolumetricSettings;
use voidlith::gfx::{DitherAnchor, DitherPattern, Gi, GfxConfig, Scaling, ScreenFilters, Settings, TextureFilter};
use voidlith::sim::camera::Camera;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn skill_text(rel: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("skills").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
}

/// Parses a Markdown table under `heading` into `field -> default` pairs from columns 0 and 1.
fn parse_defaults_table(doc: &str, heading: &str) -> BTreeMap<String, String> {
    let start = doc.find(heading).unwrap_or_else(|| panic!("missing heading '{heading}'"));
    let mut rows = BTreeMap::new();
    let mut in_table = false;
    for line in doc[start..].lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.starts_with("## ") {
            break;
        }
        if !trimmed.starts_with('|') {
            if in_table {
                break;
            }
            continue;
        }
        in_table = true;
        let cols: Vec<&str> = trimmed.trim_matches('|').split('|').map(str::trim).collect();
        if cols.len() < 2 || cols[0] == "Field / builder" || cols[0].starts_with("---") {
            continue;
        }
        let key = cols[0].trim_matches('`').to_string();
        let val = cols[1].trim_matches('`').to_string();
        rows.insert(key, val);
    }
    rows
}

#[test]
fn game_loop_config_table_matches_live_config_defaults() {
    let doc = skill_text("voidlith/references/game-loop.md");
    let table = parse_defaults_table(&doc, "## `Config` key fields and builders");
    let cfg = Config::new("test");

    let expected_virtual = format!("({}, {})", cfg.gfx.virtual_size.0, cfg.gfx.virtual_size.1);
    assert_eq!(table.get("Config::virtual_size(w, h)").map(String::as_str), Some(expected_virtual.as_str()));
    assert_eq!(table.get("Config::tick_rate").map(String::as_str), Some(cfg.tick_rate.to_string().as_str()));
    assert_eq!(table.get("Config::window_scale").map(String::as_str), Some(cfg.window_scale.to_string().as_str()));
    assert_eq!(table.get("Config::vsync").map(String::as_str), Some(cfg.vsync.to_string().as_str()));
    assert_eq!(table.get("Config::seed").map(String::as_str), Some(cfg.seed.to_string().as_str()));
    assert_eq!(table.get("Config::audio").map(String::as_str), Some(cfg.audio.to_string().as_str()));
    assert_eq!(table.get("Config::max_actors").map(String::as_str), Some(cfg.max_actors.to_string().as_str()));
    assert_eq!(
        table.get("Config::arena_bytes").map(|s| s.replace('_', "")),
        Some(cfg.arena_bytes.to_string())
    );
    assert_eq!(table.get("Config::show_stats").map(String::as_str), Some(cfg.show_stats.to_string().as_str()));
    assert_eq!(table.get("Config::icon").map(String::as_str), Some(if cfg.icon.is_none() { "None" } else { "Some" }));
    assert_eq!(
        table.get("Config::replay_input(log)").map(String::as_str),
        Some(if cfg.replay_input.is_none() { "None" } else { "Some" })
    );

    #[cfg(feature = "save")]
    assert_eq!(table.get("Config::save_version").map(String::as_str), Some(if cfg.save_version.is_empty() { "\"\"" } else { cfg.save_version.as_str() }));
    #[cfg(feature = "rewind")]
    {
        assert_eq!(table.get("Config::rewind_ticks(n)").map(String::as_str), Some(cfg.rewind_ticks.to_string().as_str()));
        assert_eq!(
            table.get("Config::time_controls(n)").map(String::as_str),
            Some(cfg.time_controls_ticks.to_string().as_str())
        );
    }
    #[cfg(feature = "clips")]
    assert_eq!(table.get("Config::clips(secs)").map(String::as_str), Some(cfg.clip_seconds.to_string().as_str()));
    #[cfg(feature = "bugs")]
    {
        assert_eq!(table.get("Config::bugs(secs)").map(String::as_str), Some(cfg.bug_seconds.to_string().as_str()));
        assert_eq!(
            table.get("Config::bug_report(report)").map(String::as_str),
            Some(if cfg.bug_report.is_none() { "None" } else { "Some" })
        );
    }

    // Verify Config::pixel_art(320, 180) matches what game-loop.md describes.
    let pa = Config::new("test").pixel_art(320, 180);
    assert_eq!(pa.gfx.virtual_size, (320, 180));
    assert_eq!(pa.gfx.atlas_page_size, 2048);
    assert_eq!(pa.gfx.settings.scaling, Scaling::Integer);
    assert!(pa.gfx.settings.pixel_snap);
    assert_eq!(pa.gfx.settings.default_filter, TextureFilter::Nearest);
    assert_eq!(pa.window_scale, 4);
}

#[test]
fn visuals_and_profiles_skills_match_live_gfx_and_settings_defaults() {
    let gfx = GfxConfig::default();
    let pa_gfx = GfxConfig::pixel_art();
    let compact = GfxConfig::compact();
    let settings = Settings::default();
    let pa_settings = Settings::pixel_art();

    // Live defaults sanity
    assert_eq!(gfx.virtual_size, (1920, 1080));
    assert_eq!((gfx.atlas_pages, gfx.atlas_page_size), (2, 4096));
    assert_eq!(pa_gfx.virtual_size, (320, 180));
    assert_eq!(pa_gfx.atlas_page_size, 2048);
    assert_eq!((compact.virtual_size, compact.atlas_pages, compact.atlas_page_size), ((320, 180), 1, 2048));
    assert_eq!(settings.scaling, Scaling::Fit);
    assert!(!settings.pixel_snap);
    assert_eq!(settings.default_filter, TextureFilter::Linear);
    assert_eq!(pa_settings.scaling, Scaling::Integer);
    assert!(pa_settings.pixel_snap);
    assert_eq!(pa_settings.default_filter, TextureFilter::Nearest);

    let visuals = skill_text("voidlith-visuals/SKILL.md");
    assert!(
        !visuals.contains("low-resolution HDR pipeline"),
        "voidlith-visuals/SKILL.md must not describe default pipeline as low-resolution"
    );
    let default_vsize = format!("{}×{}", gfx.virtual_size.0, gfx.virtual_size.1);
    assert!(visuals.contains(&default_vsize), "voidlith-visuals/SKILL.md must document {default_vsize}");
    assert!(visuals.contains("Scaling::Fit"), "voidlith-visuals/SKILL.md must document Scaling::Fit");
    assert!(visuals.contains("Scaling::Integer"), "voidlith-visuals/SKILL.md must document Scaling::Integer for pixel_art");
    assert!(visuals.contains("Settings::pixel_snap"), "voidlith-visuals/SKILL.md must document Settings::pixel_snap");
    assert!(visuals.contains("TextureFilter::Linear"), "voidlith-visuals/SKILL.md must document TextureFilter::Linear");
    assert!(visuals.contains("TextureFilter::Nearest"), "voidlith-visuals/SKILL.md must document TextureFilter::Nearest");

    let features = skill_text("voidlith/references/features-and-profiles.md");
    let default_section = features
        .split("`GfxConfig::default()`")
        .nth(1)
        .and_then(|s| s.split("`GfxConfig::pixel_art()`").next())
        .expect("features-and-profiles.md must describe GfxConfig::default() before GfxConfig::pixel_art()");
    let default_atlas = format!("two {}×{} atlas pages", gfx.atlas_page_size, gfx.atlas_page_size);
    let pixel_art_atlas = format!("two {}×{} atlas pages", pa_gfx.atlas_page_size, pa_gfx.atlas_page_size);
    let compact_atlas = format!("one {}×{} atlas page", compact.atlas_page_size, compact.atlas_page_size);
    assert!(
        default_section.contains(&default_vsize) && default_section.contains(&default_atlas),
        "GfxConfig::default() section must state '{default_vsize}' and '{default_atlas}'"
    );
    assert!(
        !default_section.contains("2048×2048"),
        "GfxConfig::default() section must not claim 2048×2048 atlas pages"
    );
    assert!(
        features.contains(&pixel_art_atlas),
        "features-and-profiles.md must state '{pixel_art_atlas}' for GfxConfig::pixel_art()"
    );
    assert!(
        features.contains(&compact_atlas),
        "features-and-profiles.md must state '{compact_atlas}' for GfxConfig::compact()"
    );

    // Check lighting & palette defaults referenced in visuals docs
    let lighting_doc = skill_text("voidlith-visuals/references/lighting-and-grounding.md");
    assert!(!settings.lighting);
    assert_eq!(settings.penetration, 14.0);
    assert_eq!(settings.ao_strength, 0.0);
    assert_eq!(settings.ao_radius, 8.0);
    assert_eq!(settings.gi, Gi::Off);
    assert_eq!(
        Gi::radiance_cascades(),
        Gi::RadianceCascades { cascades: 5, interval: 1.0, strength: 3.0, bounce: 0.8 }
    );
    let vol = VolumetricSettings::default();
    assert!(vol.enabled && vol.steps == 24);
    assert!(lighting_doc.contains("5 cascades, interval 1.0, strength 3.0, bounce 0.8"));
    assert!(lighting_doc.contains("default `14.0`"));
    assert!(lighting_doc.contains("default `8.0`"));
    assert!(lighting_doc.contains("default `24`"));

    let palettes_doc = skill_text("voidlith-visuals/references/palettes-and-effects.md");
    assert_eq!(settings.dither, 1.0);
    assert_eq!(settings.dither_bias, 0.03);
    assert_eq!(settings.dither_pattern, DitherPattern::Bayer4);
    assert_eq!(settings.dither_anchor, DitherAnchor::World);
    assert_eq!(settings.bloom, 0.0);
    assert_eq!(settings.bloom_threshold, 1.2);
    assert_eq!(settings.screen_filters, ScreenFilters::default());
    assert!(palettes_doc.contains("default `1.0`"));
    assert!(palettes_doc.contains("default `0.03`"));
    assert!(palettes_doc.contains("`DitherPattern::Bayer4` (default)"));
    assert!(palettes_doc.contains("`DitherAnchor::World` (default"));
    assert!(palettes_doc.contains("default `1.2`"));
}

#[test]
fn camera_and_verify_skills_match_live_camera_and_diagnostics_defaults() {
    let cam = Camera::new(Vec2::new(1920.0, 1080.0), Vec2::ZERO);
    assert!(!cam.pixel_snap);
    assert_eq!(cam.zoom, 1.0);
    assert_eq!(cam.jump, 32.0);
    assert_eq!(cam.ease, 0.1);
    assert_eq!(cam.lead, 0.2);
    assert_eq!(cam.lead_max, 32.0);

    let core_skill = skill_text("voidlith/SKILL.md");
    assert!(
        !core_skill.contains(", pixel-snapped camera follow,"),
        "voidlith/SKILL.md must not claim camera follow is pixel-snapped by default"
    );

    let input_cam = skill_text("voidlith/references/input-camera-audio.md");
    assert!(
        !input_cam.contains("It tracks the target's **snapped** whole-pixel position"),
        "input-camera-audio.md must not claim Camera snaps by default"
    );
    assert!(
        input_cam.contains("pixel_snap") && input_cam.contains("false"),
        "input-camera-audio.md must document that pixel_snap defaults to false"
    );

    let diag_doc = skill_text("voidlith-verify/references/diagnostics-and-bugs.md");
    assert!(
        diag_doc.contains("all seven runtime error sinks") && diag_doc.contains("DiagnosticReport::prefs_errors"),
        "diagnostics-and-bugs.md must reflect all seven DiagnosticReport sinks including prefs_errors"
    );
}
