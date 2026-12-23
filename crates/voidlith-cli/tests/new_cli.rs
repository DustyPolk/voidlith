//! Black-box CLI subprocess tests for `voidlith new`.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-new-{label}-{}-{id}", std::process::id()));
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

#[test]
fn default_git_dep_scaffolds_complete_project_with_profiles_and_skills() {
    let parent = temp_dir("default-git");
    let out = run_cli_in(&parent, &["new", "my-game", "--json"]);
    assert!(out.status.success(), "stderr: {}\nstdout: {}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));

    let v: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(v["ok"], true);
    assert_eq!(v["command"], "new");
    assert_eq!(v["name"], "my-game");
    assert_eq!(v["dependency"]["kind"], "git");
    assert_eq!(v["dependency"]["url"], "https://github.com/DustyPolk/voidlith");
    // A release pins its own tag; a development version (`-dev`) follows `main`.
    let version = env!("CARGO_PKG_VERSION");
    let tag = (!version.contains('-')).then(|| format!("v{version}"));
    assert_eq!(v["dependency"].get("tag").and_then(Value::as_str), tag.as_deref());
    assert_eq!(v["skills_mode"], "all");
    assert_eq!(v["agents_md"], "written");
    assert_eq!(v["claude_md"], "written");
    assert_eq!(v["gemini_md"], "written");
    assert!(!v["files_written"].as_array().unwrap().is_empty());

    let project = parent.join("my-game");
    let cargo_toml = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
    assert!(cargo_toml.contains("name = \"my-game\""), "Cargo.toml:\n{cargo_toml}");
    assert!(cargo_toml.contains("edition = \"2024\""), "Cargo.toml:\n{cargo_toml}");
    let pin = tag.map(|t| format!(", tag = \"{t}\"")).unwrap_or_default();
    assert!(
        cargo_toml.contains(&format!("voidlith = {{ git = \"https://github.com/DustyPolk/voidlith\"{pin}, default-features = false, features = [\"game-2d\"] }}")),
        "Cargo.toml:\n{cargo_toml}"
    );
    assert!(cargo_toml.contains("[profile.dev]\nopt-level = 1"), "Cargo.toml:\n{cargo_toml}");
    assert!(cargo_toml.contains("[profile.dev.package.\"*\"]\nopt-level = 3\ndebug = \"line-tables-only\""), "Cargo.toml:\n{cargo_toml}");
    assert!(cargo_toml.contains("[profile.dev-fast]\ninherits = \"dev\"\nopt-level = 0\ndebug = \"line-tables-only\""), "Cargo.toml:\n{cargo_toml}");
    assert!(cargo_toml.contains("[profile.release]\nlto = \"thin\""), "Cargo.toml:\n{cargo_toml}");

    assert!(project.join("src/lib.rs").is_file());
    assert!(project.join("src/main.rs").is_file());
    assert!(project.join("tests/smoke.rs").is_file());
    assert!(project.join("assets/icon.png").is_file());
    assert!(project.join(".gitignore").is_file());
    assert!(std::fs::read_to_string(project.join(".gitignore")).unwrap().contains("/target"));

    let expected_agents = std::fs::read(repo_root().join("skills/AGENTS.template.md")).unwrap();
    assert_eq!(std::fs::read(project.join("AGENTS.md")).unwrap(), expected_agents);
    assert_eq!(std::fs::read_to_string(project.join("CLAUDE.md")).unwrap(), "@AGENTS.md\n");
    assert_eq!(std::fs::read_to_string(project.join("GEMINI.md")).unwrap(), "@AGENTS.md\n");

    for skill in ["voidlith", "voidlith-assets", "voidlith-new-game", "voidlith-sim", "voidlith-verify", "voidlith-visuals"] {
        assert!(project.join(".agents/skills").join(skill).join("SKILL.md").is_file(), "missing .agents skill {skill}");
        assert!(project.join(".claude/skills").join(skill).join("SKILL.md").is_file(), "missing .claude skill {skill}");
        assert!(project.join(".gemini/skills").join(skill).join("SKILL.md").is_file(), "missing .gemini skill {skill}");
    }
    assert!(!project.join(".agents/skills/AGENTS.template.md").exists());
    assert!(!project.join(".claude/skills/AGENTS.template.md").exists());
    assert!(!project.join(".gemini/skills/AGENTS.template.md").exists());
}

#[test]
fn dir_skills_no_skills_and_no_agents_md_options_work() {
    let work = temp_dir("options");

    // --dir + --skills claude + --no-agents-md
    let dest1 = work.join("custom-claude");
    let d1 = dest1.to_string_lossy().into_owned();
    let out = run_cli_in(&work, &["new", "alpha_game", "--dir", &d1, "--skills", "claude", "--no-agents-md", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["skills_mode"], "claude");
    assert_eq!(v["agents_md"], "disabled");
    assert!(dest1.join("Cargo.toml").is_file());
    assert!(dest1.join(".claude/skills/voidlith/SKILL.md").is_file());
    assert!(!dest1.join(".agents/skills").exists());
    assert!(!dest1.join("AGENTS.md").exists());

    // --skills both
    let dest2 = work.join("custom-both");
    let d2 = dest2.to_string_lossy().into_owned();
    let out = run_cli_in(&work, &["new", "beta-game", "--dir", &d2, "--skills", "both", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["skills_mode"], "both");
    assert!(dest2.join(".agents/skills/voidlith/SKILL.md").is_file());
    assert!(dest2.join(".claude/skills/voidlith/SKILL.md").is_file());
    assert!(dest2.join("AGENTS.md").is_file());

    // --skills gemini
    let dest2b = work.join("custom-gemini");
    let d2b = dest2b.to_string_lossy().into_owned();
    let out = run_cli_in(&work, &["new", "epsilon", "--dir", &d2b, "--skills", "gemini", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["skills_mode"], "gemini");
    assert_eq!(v["gemini_md"], "written");
    assert!(dest2b.join(".gemini/skills/voidlith/SKILL.md").is_file());
    assert!(!dest2b.join(".agents/skills").exists());
    assert!(!dest2b.join(".claude/skills").exists());
    assert!(dest2b.join("AGENTS.md").is_file());
    assert_eq!(std::fs::read_to_string(dest2b.join("GEMINI.md")).unwrap(), "@AGENTS.md\n");
    assert!(!dest2b.join("CLAUDE.md").exists());

    // --no-skills
    let dest3 = work.join("custom-noskills");
    let d3 = dest3.to_string_lossy().into_owned();
    let out = run_cli_in(&work, &["new", "gamma", "--dir", &d3, "--no-skills", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["skills_mode"], "none");
    assert!(!dest3.join(".agents/skills").exists());
    assert!(!dest3.join(".claude/skills").exists());
    assert!(dest3.join("AGENTS.md").is_file());

    // --skills none (human mode)
    let dest4 = work.join("custom-none");
    let d4 = dest4.to_string_lossy().into_owned();
    let out = run_cli_in(&work, &["new", "delta", "--dir", &d4, "--skills", "none", "--no-agents-md"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Created voidlith project 'delta'"));
    assert!(!dest4.join(".agents").exists());
    assert!(!dest4.join("AGENTS.md").exists());
}

#[test]
fn rejects_invalid_crate_names_conflicts_and_non_empty_destination() {
    let work = temp_dir("errors");

    for bad_name in ["123game", "bad/name", "bad name", "fn", "bad.name", "-leading"] {
        let out = run_cli_in(&work, &["new", bad_name, "--json"]);
        assert!(!out.status.success(), "expected failure for crate name '{bad_name}'");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["ok"], false);
    }

    // Conflicting --skills + --no-skills
    let out = run_cli_in(&work, &["new", "ok-name", "--skills", "claude", "--no-skills", "--json"]);
    assert_eq!(out.status.code(), Some(2));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], false);

    // Existing non-empty destination is refused without touching existing files
    let existing = work.join("occupied");
    std::fs::create_dir_all(&existing).unwrap();
    std::fs::write(existing.join("keep.txt"), "do not overwrite").unwrap();
    let out = run_cli_in(&work, &["new", "occupied", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(std::fs::read_to_string(existing.join("keep.txt")).unwrap(), "do not overwrite");
    assert!(!existing.join("Cargo.toml").exists());
}

#[test]
fn end_to_end_path_scaffold_passes_check_and_cargo_test() {
    let work = temp_dir("e2e");
    let repo = repo_root();
    let repo_str = repo.to_string_lossy().into_owned();

    // Name the crate `game` to also verify no collision with `voidlith::prelude::Game`.
    let out = run_cli_in(&work, &["new", "game", "--path", &repo_str, "--json"]);
    assert!(out.status.success(), "stderr: {}\nstdout: {}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["dependency"]["kind"], "path");

    let project = work.join("game");
    let cargo_toml = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
    assert!(cargo_toml.contains("path = "), "expected path dep in Cargo.toml:\n{cargo_toml}");
    assert!(!cargo_toml.contains("git = "), "unexpected git dep in Cargo.toml:\n{cargo_toml}");
    assert!(cargo_toml.contains("default-features = false, features = [\"game-2d\"]"));

    // 1. `voidlith check` passes on the scaffolded project root.
    let check_out = run_cli_in(&project, &["check", ".", "--json"]);
    assert!(check_out.status.success(), "voidlith check failed: {}", String::from_utf8_lossy(&check_out.stdout));
    let cv: Value = serde_json::from_slice(&check_out.stdout).unwrap();
    assert_eq!(cv["ok"], true);
    assert_eq!(cv["summary"]["failed"], 0);

    // Shared target dir on main disk (inside CARGO_TARGET_TMPDIR, never /tmp).
    let e2e_target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("e2e-new-cargo-target");
    std::fs::create_dir_all(&e2e_target).unwrap();

    // 2. Pure-CPU pass under VOIDLITH_NO_GPU=1 compiles cleanly (warnings denied) and passes.
    let no_gpu = Command::new("cargo")
        .current_dir(&project)
        .args(["test", "--all-targets"])
        .env("CARGO_TARGET_DIR", &e2e_target)
        .env("VOIDLITH_NO_GPU", "1")
        .env("RUSTFLAGS", "-D warnings")
        .output()
        .expect("run cargo test with VOIDLITH_NO_GPU=1");
    assert!(
        no_gpu.status.success(),
        "scaffolded project failed `VOIDLITH_NO_GPU=1 cargo test`:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&no_gpu.stdout),
        String::from_utf8_lossy(&no_gpu.stderr)
    );
    let (no_gpu_out, no_gpu_err) = (String::from_utf8_lossy(&no_gpu.stdout), String::from_utf8_lossy(&no_gpu.stderr));
    assert!(no_gpu_out.contains("test walking_into_the_coin_scores ... ok"), "the game's own logic did not run with no GPU:\n{no_gpu_out}");
    assert!(no_gpu_err.contains("SKIPPED the_frame_shows_the_floor"), "the skipped GPU test is not named in what `cargo test` prints:\n{no_gpu_err}");

    // 3. When a GPU is available (outer VOIDLITH_NO_GPU unset), also run the full GPU smoke test.
    if std::env::var_os("VOIDLITH_NO_GPU").is_none() {
        let gpu_run = Command::new("cargo")
            .current_dir(&project)
            .args(["test", "--all-targets"])
            .env("CARGO_TARGET_DIR", &e2e_target)
            .env_remove("VOIDLITH_NO_GPU")
            .env("RUSTFLAGS", "-D warnings")
            .output()
            .expect("run cargo test with GPU");
        assert!(
            gpu_run.status.success(),
            "scaffolded project failed GPU `cargo test`:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&gpu_run.stdout),
            String::from_utf8_lossy(&gpu_run.stderr)
        );
    }
}
