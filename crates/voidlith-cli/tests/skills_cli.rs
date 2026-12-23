//! Black-box CLI subprocess tests for `voidlith skills install`.

use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(1);

const EXPECTED_SKILLS: &[&str] = &["voidlith", "voidlith-assets", "voidlith-new-game", "voidlith-sim", "voidlith-verify", "voidlith-visuals"];

fn temp_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-skills-{label}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf()
}

fn run_cli_in(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_voidlith"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("spawn voidlith")
}

/// Collects every file under `root` as `(relative_posix_path -> bytes)`.
fn collect_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, cur: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let mut entries: Vec<_> = std::fs::read_dir(cur).unwrap().map(|e| e.unwrap()).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                let rel = path.strip_prefix(base).unwrap();
                let key = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
                out.insert(key, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    if root.is_dir() {
        walk(root, root, &mut out);
    }
    out
}

/// Collects the expected skill files from the repo's `skills/` directory (excluding `AGENTS.template.md`).
fn expected_skill_tree() -> BTreeMap<String, Vec<u8>> {
    let skills_root = repo_root().join("skills");
    let mut out = BTreeMap::new();
    for skill in EXPECTED_SKILLS {
        let skill_dir = skills_root.join(skill);
        for (rel, bytes) in collect_tree(&skill_dir) {
            out.insert(format!("{skill}/{rel}"), bytes);
        }
    }
    out
}

#[test]
fn default_installs_all_harness_skills_and_instruction_files_byte_for_byte() {
    let dir = temp_dir("default");
    let out = run_cli_in(&dir, &["skills", "install", "--json"]);
    assert!(out.status.success(), "stderr: {}\nstdout: {}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));

    let v: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(v["ok"], true);
    assert_eq!(v["command"], "skills install");
    assert_eq!(v["agents_md"], "written");
    assert_eq!(v["claude_md"], "written");
    assert_eq!(v["gemini_md"], "written");

    let skills: Vec<&str> = v["skills"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
    assert_eq!(skills, EXPECTED_SKILLS);
    assert_eq!(v["targets"].as_array().unwrap().len(), 3);
    assert!(!v["files_written"].as_array().unwrap().is_empty());

    let expected = expected_skill_tree();
    assert_eq!(collect_tree(&dir.join(".agents/skills")), expected, ".agents/skills must match repo skills/ byte-for-byte");
    assert_eq!(collect_tree(&dir.join(".claude/skills")), expected, ".claude/skills must match repo skills/ byte-for-byte");
    assert_eq!(collect_tree(&dir.join(".gemini/skills")), expected, ".gemini/skills must match repo skills/ byte-for-byte");
    assert!(!dir.join(".agents/skills/AGENTS.template.md").exists());
    assert!(!dir.join(".claude/skills/AGENTS.template.md").exists());
    assert!(!dir.join(".gemini/skills/AGENTS.template.md").exists());

    let expected_agents = std::fs::read(repo_root().join("skills/AGENTS.template.md")).unwrap();
    assert_eq!(std::fs::read(dir.join("AGENTS.md")).unwrap(), expected_agents, "AGENTS.md must match skills/AGENTS.template.md byte-for-byte");
    assert_eq!(std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap(), "@AGENTS.md\n");
    assert_eq!(std::fs::read_to_string(dir.join("GEMINI.md")).unwrap(), "@AGENTS.md\n");
}

#[test]
fn agents_claude_gemini_both_dir_root_and_no_agents_md_targets_work() {
    let expected = expected_skill_tree();

    // --agents
    let agents_dir = temp_dir("agents");
    let out = run_cli_in(&agents_dir, &["skills", "install", "--agents", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["agents_md"], "written");
    assert!(v.get("claude_md").is_none());
    assert!(v.get("gemini_md").is_none());
    assert_eq!(collect_tree(&agents_dir.join(".agents/skills")), expected);
    assert!(!agents_dir.join(".claude/skills").exists());
    assert!(!agents_dir.join(".gemini/skills").exists());
    assert!(agents_dir.join("AGENTS.md").is_file());
    assert!(!agents_dir.join("CLAUDE.md").exists());
    assert!(!agents_dir.join("GEMINI.md").exists());

    // --claude
    let claude_dir = temp_dir("claude");
    let out = run_cli_in(&claude_dir, &["skills", "install", "--claude", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["agents_md"], "written");
    assert_eq!(v["claude_md"], "written");
    assert!(v.get("gemini_md").is_none());
    assert!(!claude_dir.join(".agents/skills").exists());
    assert!(!claude_dir.join(".gemini/skills").exists());
    assert_eq!(collect_tree(&claude_dir.join(".claude/skills")), expected);
    assert!(claude_dir.join("AGENTS.md").is_file());
    assert_eq!(std::fs::read_to_string(claude_dir.join("CLAUDE.md")).unwrap(), "@AGENTS.md\n");
    assert!(!claude_dir.join("GEMINI.md").exists());

    // --gemini
    let gemini_dir = temp_dir("gemini");
    let out = run_cli_in(&gemini_dir, &["skills", "install", "--gemini", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["agents_md"], "written");
    assert!(v.get("claude_md").is_none());
    assert_eq!(v["gemini_md"], "written");
    assert!(!gemini_dir.join(".agents/skills").exists());
    assert!(!gemini_dir.join(".claude/skills").exists());
    assert_eq!(collect_tree(&gemini_dir.join(".gemini/skills")), expected);
    assert!(gemini_dir.join("AGENTS.md").is_file());
    assert!(!gemini_dir.join("CLAUDE.md").exists());
    assert_eq!(std::fs::read_to_string(gemini_dir.join("GEMINI.md")).unwrap(), "@AGENTS.md\n");

    // --both + --no-agents-md
    let both_dir = temp_dir("both");
    let out = run_cli_in(&both_dir, &["skills", "install", "--both", "--no-agents-md", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["agents_md"], "disabled");
    assert_eq!(v["targets"].as_array().unwrap().len(), 2);
    assert_eq!(collect_tree(&both_dir.join(".agents/skills")), expected);
    assert_eq!(collect_tree(&both_dir.join(".claude/skills")), expected);
    assert!(!both_dir.join(".gemini/skills").exists());
    assert!(!both_dir.join("AGENTS.md").exists());
    assert!(!both_dir.join("CLAUDE.md").exists());
    assert!(!both_dir.join("GEMINI.md").exists());

    // --dir (relative) + --root (run from a different cwd)
    let work_cwd = temp_dir("cwd");
    let project_root = temp_dir("root");
    let root_str = project_root.to_string_lossy().into_owned();
    let out = run_cli_in(&work_cwd, &["skills", "install", "--root", &root_str, "--dir", "custom/skills", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["agents_md"], "written");
    assert_eq!(collect_tree(&project_root.join("custom/skills")), expected);
    assert!(project_root.join("AGENTS.md").is_file());
    assert!(!work_cwd.join("AGENTS.md").exists());

    // --dir (absolute)
    let abs_target = temp_dir("abs-target").join("my-skills");
    let abs_str = abs_target.to_string_lossy().into_owned();
    let out = run_cli_in(&work_cwd, &["skills", "install", "--dir", &abs_str, "--no-agents-md"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(collect_tree(&abs_target), expected);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Installed 6 skills"));
}

#[test]
fn existing_agents_md_is_preserved_unless_force_is_set() {
    let dir = temp_dir("preserve-agents");
    let custom = "# My Custom Game AGENTS.md\nDo not clobber me.\n";
    std::fs::write(dir.join("AGENTS.md"), custom).unwrap();

    let out = run_cli_in(&dir, &["skills", "install", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["agents_md"], "skipped_existing");
    assert_eq!(std::fs::read_to_string(dir.join("AGENTS.md")).unwrap(), custom);

    // With --force, AGENTS.md is overwritten with the template.
    let out = run_cli_in(&dir, &["skills", "install", "--force", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["agents_md"], "overwritten");
    let expected_agents = std::fs::read_to_string(repo_root().join("skills/AGENTS.template.md")).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("AGENTS.md")).unwrap(), expected_agents);
}

#[test]
fn conflicting_flags_and_unknown_subcommand_exit_with_usage_code_2() {
    let dir = temp_dir("usage-err");

    let out = run_cli_in(&dir, &["skills", "install", "--claude", "--both", "--json"]);
    assert_eq!(out.status.code(), Some(2));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], false);

    let out = run_cli_in(&dir, &["skills", "unknown", "--json"]);
    assert_eq!(out.status.code(), Some(2));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], false);
}

#[test]
fn workspace_crates_declare_dual_mit_or_apache2_license_and_root_texts_exist() {
    let root = repo_root();

    let mit = std::fs::read_to_string(root.join("LICENSE-MIT")).expect("LICENSE-MIT must exist at repository root");
    assert!(mit.contains("MIT License"), "LICENSE-MIT should contain the MIT License header");
    assert!(
        mit.contains("Permission is hereby granted, free of charge"),
        "LICENSE-MIT should contain standard MIT permission text"
    );

    let apache = std::fs::read_to_string(root.join("LICENSE-APACHE")).expect("LICENSE-APACHE must exist at repository root");
    assert!(apache.contains("Apache License"), "LICENSE-APACHE should contain the Apache License header");
    assert!(
        apache.contains("Version 2.0, January 2004"),
        "LICENSE-APACHE should contain the Apache 2.0 version header"
    );

    let out = Command::new(env!("CARGO"))
        .current_dir(&root)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()
        .expect("run cargo metadata");
    assert!(out.status.success(), "cargo metadata failed: {}", String::from_utf8_lossy(&out.stderr));

    let meta: Value = serde_json::from_slice(&out.stdout).expect("valid cargo metadata JSON");
    let packages = meta["packages"].as_array().expect("packages array");
    let expected_crates = ["voidlith", "voidlith-sim", "voidlith-gfx", "voidlith-sound", "voidlith-cli"];
    for crate_name in expected_crates {
        let pkg = packages
            .iter()
            .find(|p| p["name"].as_str() == Some(crate_name))
            .unwrap_or_else(|| panic!("expected workspace package '{crate_name}' in cargo metadata"));
        assert_eq!(
            pkg["license"].as_str(),
            Some("MIT OR Apache-2.0"),
            "workspace crate '{crate_name}' must declare license = \"MIT OR Apache-2.0\""
        );
    }
    for pkg in packages {
        let name = pkg["name"].as_str().unwrap_or("<unknown>");
        assert_eq!(
            pkg["license"].as_str(),
            Some("MIT OR Apache-2.0"),
            "every workspace crate (including '{name}') must declare license = \"MIT OR Apache-2.0\""
        );
    }
}

#[test]
fn installed_skills_state_current_defaults_without_stale_legacy_claims() {
    let dir = temp_dir("defaults-audit");
    let out = run_cli_in(&dir, &["skills", "install", "--agents", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));

    let skills_root = dir.join(".agents/skills");
    let visuals = std::fs::read_to_string(skills_root.join("voidlith-visuals/SKILL.md")).unwrap();
    let core_skill = std::fs::read_to_string(skills_root.join("voidlith/SKILL.md")).unwrap();
    let features = std::fs::read_to_string(skills_root.join("voidlith/references/features-and-profiles.md")).unwrap();
    let input_cam = std::fs::read_to_string(skills_root.join("voidlith/references/input-camera-audio.md")).unwrap();
    let diag = std::fs::read_to_string(skills_root.join("voidlith-verify/references/diagnostics-and-bugs.md")).unwrap();

    // voidlith-visuals/SKILL.md must not claim low-resolution defaults and must document HD defaults.
    assert!(
        !visuals.contains("low-resolution HDR pipeline"),
        "installed voidlith-visuals/SKILL.md must not describe the default pipeline as low-resolution"
    );
    assert!(visuals.contains("1920×1080"), "voidlith-visuals/SKILL.md must state 1920×1080 default virtual_size");
    assert!(visuals.contains("Scaling::Fit"), "voidlith-visuals/SKILL.md must state Scaling::Fit default");
    assert!(
        visuals.contains("Settings::pixel_snap") && visuals.contains("TextureFilter::Linear"),
        "voidlith-visuals/SKILL.md must state pixel_snap and TextureFilter::Linear defaults"
    );

    // GfxConfig::default() atlas page size is two 4096×4096 pages, not 2048×2048.
    let default_gfx_sentence = features
        .split("`GfxConfig::default()`")
        .nth(1)
        .and_then(|s| s.split("`GfxConfig::pixel_art()`").next())
        .expect("installed features-and-profiles.md must describe GfxConfig::default()");
    assert!(
        !default_gfx_sentence.contains("2048×2048"),
        "installed features-and-profiles.md must not claim GfxConfig::default() uses 2048×2048 atlas pages"
    );
    assert!(
        default_gfx_sentence.contains("two 4096×4096 atlas pages"),
        "installed features-and-profiles.md must state GfxConfig::default() uses two 4096×4096 atlas pages"
    );

    // Camera::pixel_snap defaults to false (sub-pixel tracking), with opt-in .pixel_snap(true).
    let cam = voidlith_sim::camera::Camera::new(glam::Vec2::new(1920.0, 1080.0), glam::Vec2::ZERO);
    assert!(!cam.pixel_snap, "sanity: Camera::new defaults pixel_snap to false");
    assert!(
        !core_skill.contains(", pixel-snapped camera follow,"),
        "installed voidlith/SKILL.md must not describe default camera follow as unconditionally pixel-snapped"
    );
    assert!(
        !input_cam.contains("It tracks the target's **snapped** whole-pixel position"),
        "installed input-camera-audio.md must not claim Camera tracks snapped whole pixels by default"
    );
    assert!(
        input_cam.contains("pixel_snap") && input_cam.contains("false"),
        "installed input-camera-audio.md must state Camera::pixel_snap defaults to false"
    );

    // DiagnosticReport has seven runtime error sinks (including prefs_errors).
    assert!(
        diag.contains("all seven runtime error sinks") && diag.contains("DiagnosticReport::prefs_errors"),
        "installed diagnostics-and-bugs.md must match DiagnosticReport's seven error sinks"
    );
}
