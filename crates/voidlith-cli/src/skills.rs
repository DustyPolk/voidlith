//! `voidlith skills install [options] [--json]` — offline installer for embedded portable
//! `voidlith*` skills and starter `AGENTS.md` (SPEC.md, ADR-0013).

use crate::cli::{OutputMode, next_nonempty};
use crate::output;
use serde::Serialize;
use std::path::{Path, PathBuf};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/embedded_skills.rs"));
}

pub use embedded::{AGENTS_TEMPLATE, EMBEDDED_SKILLS};

pub const SHIM_AGENTS_MD: &str = "@AGENTS.md\n";

pub const SKILLS_USAGE: &str = "\
voidlith skills — install embedded portable voidlith agent skills offline

USAGE:
    voidlith skills install [options] [--json]

OPTIONS:
    --all                 Install for Gemini/Antigravity, Claude Code, and Gemini CLI
                          (<root>/.agents/skills, .claude/skills, .gemini/skills) [default]
    --agents              Install only into <root>/.agents/skills (Antigravity / Codex)
    --claude              Install only into <root>/.claude/skills (Claude Code)
    --gemini              Install only into <root>/.gemini/skills (Gemini CLI)
    --both                Install into <root>/.agents/skills and <root>/.claude/skills
    --dir <path>          Install into a custom skills directory (relative to <root> unless absolute)
    --root <project-dir>  Project root directory (default: .)
    --no-agents-md        Do not create or touch AGENTS.md, CLAUDE.md, or GEMINI.md
    --force               Overwrite existing AGENTS.md, CLAUDE.md, or GEMINI.md files

GLOBAL OPTIONS:
    --json                Emit machine-readable JSON to stdout
    -h, --help            Print help information

Default target: --all (.agents/skills, .claude/skills, and .gemini/skills, plus AGENTS.md, CLAUDE.md, and GEMINI.md).";

/// Target directory selector for skill installation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillTarget {
    All,
    Agents,
    Claude,
    Gemini,
    Both,
    Dir(PathBuf),
}

impl SkillTarget {
    fn includes_claude(&self) -> bool {
        matches!(self, Self::All | Self::Both | Self::Claude)
    }

    fn includes_gemini(&self) -> bool {
        matches!(self, Self::All | Self::Gemini)
    }
}

/// Parsed `voidlith skills` action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillsCommand {
    Install {
        target: SkillTarget,
        root: PathBuf,
        no_agents_md: bool,
        force: bool,
    },
}

/// Outcome of writing/skipping the starter `AGENTS.md`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AgentsMdStatus {
    Written,
    Overwritten,
    SkippedExisting,
    Disabled,
}

impl AgentsMdStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Written => "written",
            Self::Overwritten => "overwritten",
            Self::SkippedExisting => "skipped_existing",
            Self::Disabled => "disabled",
        }
    }
}

/// Result of installing embedded skills (and optionally `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`) into a project root.
#[derive(Clone, Debug)]
pub struct InstallOutcome {
    pub targets: Vec<PathBuf>,
    pub skills: Vec<&'static str>,
    pub files_written: Vec<PathBuf>,
    pub agents_md: AgentsMdStatus,
    pub agents_md_path: Option<PathBuf>,
    pub claude_md: AgentsMdStatus,
    pub claude_md_path: Option<PathBuf>,
    pub gemini_md: AgentsMdStatus,
    pub gemini_md_path: Option<PathBuf>,
}

#[derive(Serialize)]
struct SkillsInstallOutput {
    ok: bool,
    command: &'static str,
    targets: Vec<String>,
    skills: Vec<&'static str>,
    files_written: Vec<String>,
    agents_md: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    agents_md_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    claude_md: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    claude_md_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gemini_md: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gemini_md_path: Option<String>,
}

/// Parses arguments after `voidlith skills`. Returns `Ok(None)` when help was requested.
pub fn parse_skills_args(args: &[String]) -> Result<Option<SkillsCommand>, String> {
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        return Ok(None);
    }

    let action = args[0].as_str();
    let tail = &args[1..];
    if action != "install" {
        return Err(format!("unknown skills action '{action}'. Expected 'install'. Run `voidlith skills --help` for usage."));
    }
    if tail.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(None);
    }

    let mut target: Option<SkillTarget> = None;
    let mut root = PathBuf::from(".");
    let mut no_agents_md = false;
    let mut force = false;

    let mut i = 0;
    while i < tail.len() {
        match tail[i].as_str() {
            "--all" => {
                set_target(&mut target, SkillTarget::All)?;
            }
            "--agents" => {
                set_target(&mut target, SkillTarget::Agents)?;
            }
            "--claude" => {
                set_target(&mut target, SkillTarget::Claude)?;
            }
            "--gemini" => {
                set_target(&mut target, SkillTarget::Gemini)?;
            }
            "--both" => {
                set_target(&mut target, SkillTarget::Both)?;
            }
            "--dir" => {
                let val = next_nonempty(tail, &mut i, "--dir")?;
                set_target(&mut target, SkillTarget::Dir(PathBuf::from(val)))?;
            }
            "--root" => {
                let val = next_nonempty(tail, &mut i, "--root")?;
                root = PathBuf::from(val);
            }
            "--no-agents-md" => {
                no_agents_md = true;
            }
            "--force" => {
                force = true;
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option '{other}' for 'skills install'"));
            }
            other => {
                return Err(format!("unexpected positional argument '{other}' for 'skills install'"));
            }
        }
        i += 1;
    }

    Ok(Some(SkillsCommand::Install {
        target: target.unwrap_or(SkillTarget::All),
        root,
        no_agents_md,
        force,
    }))
}

fn set_target(slot: &mut Option<SkillTarget>, next: SkillTarget) -> Result<(), String> {
    if slot.is_some() {
        return Err("conflicting target options: specify at most one of --all, --agents, --claude, --gemini, --both, or --dir".into());
    }
    *slot = Some(next);
    Ok(())
}

/// Resolves target directory paths relative to `root`.
pub fn resolve_targets(root: &Path, target: &SkillTarget) -> Vec<PathBuf> {
    match target {
        SkillTarget::All => vec![root.join(".agents").join("skills"), root.join(".claude").join("skills"), root.join(".gemini").join("skills")],
        SkillTarget::Agents => vec![root.join(".agents").join("skills")],
        SkillTarget::Claude => vec![root.join(".claude").join("skills")],
        SkillTarget::Gemini => vec![root.join(".gemini").join("skills")],
        SkillTarget::Both => vec![root.join(".agents").join("skills"), root.join(".claude").join("skills")],
        SkillTarget::Dir(dir) => {
            if dir.is_absolute() {
                vec![dir.clone()]
            } else {
                vec![root.join(dir)]
            }
        }
    }
}

fn write_instruction_file(path: PathBuf, content: &[u8], force: bool, files_written: &mut Vec<PathBuf>) -> Result<(AgentsMdStatus, Option<PathBuf>), String> {
    if path.exists() {
        if force {
            std::fs::write(&path, content).map_err(|e| format!("failed to write {}: {e}", path.display()))?;
            files_written.push(path.clone());
            Ok((AgentsMdStatus::Overwritten, Some(path)))
        } else {
            Ok((AgentsMdStatus::SkippedExisting, Some(path)))
        }
    } else {
        std::fs::write(&path, content).map_err(|e| format!("failed to write {}: {e}", path.display()))?;
        files_written.push(path.clone());
        Ok((AgentsMdStatus::Written, Some(path)))
    }
}

/// Installs embedded skills into `target` under `root`, and optionally writes `<root>/AGENTS.md`.
pub fn install_into(root: &Path, target: Option<&SkillTarget>, write_agents_md: bool, force_agents_md: bool) -> Result<InstallOutcome, String> {
    if root.exists() && !root.is_dir() {
        return Err(format!("{}: project root exists and is not a directory", root.display()));
    }

    let targets = target.map(|t| resolve_targets(root, t)).unwrap_or_default();
    let mut skills = Vec::new();
    let mut files_written = Vec::new();

    if !targets.is_empty() {
        for skill in EMBEDDED_SKILLS {
            skills.push(skill.name);
        }
        for target_dir in &targets {
            for skill in EMBEDDED_SKILLS {
                let skill_dir = target_dir.join(skill.name);
                for file in skill.files {
                    let mut dest = skill_dir.clone();
                    for part in file.rel_path.split('/') {
                        dest.push(part);
                    }
                    if let Some(parent) = dest.parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
                    }
                    std::fs::write(&dest, file.contents)
                        .map_err(|e| format!("failed to write {}: {e}", dest.display()))?;
                    files_written.push(dest);
                }
            }
        }
    }

    let (agents_md, agents_md_path, claude_md, claude_md_path, gemini_md, gemini_md_path) = if !write_agents_md {
        (AgentsMdStatus::Disabled, None, AgentsMdStatus::Disabled, None, AgentsMdStatus::Disabled, None)
    } else {
        std::fs::create_dir_all(root).map_err(|e| format!("failed to create root directory {}: {e}", root.display()))?;
        let (a_status, a_path) = write_instruction_file(root.join("AGENTS.md"), AGENTS_TEMPLATE, force_agents_md, &mut files_written)?;
        let write_claude = target.map(|t| t.includes_claude()).unwrap_or(true);
        let write_gemini = target.map(|t| t.includes_gemini()).unwrap_or(true);
        let (c_status, c_path) = if write_claude {
            write_instruction_file(root.join("CLAUDE.md"), SHIM_AGENTS_MD.as_bytes(), force_agents_md, &mut files_written)?
        } else {
            (AgentsMdStatus::Disabled, None)
        };
        let (g_status, g_path) = if write_gemini {
            write_instruction_file(root.join("GEMINI.md"), SHIM_AGENTS_MD.as_bytes(), force_agents_md, &mut files_written)?
        } else {
            (AgentsMdStatus::Disabled, None)
        };
        (a_status, a_path, c_status, c_path, g_status, g_path)
    };

    Ok(InstallOutcome {
        targets,
        skills,
        files_written,
        agents_md,
        agents_md_path,
        claude_md,
        claude_md_path,
        gemini_md,
        gemini_md_path,
    })
}

pub fn run(cmd: &SkillsCommand, mode: OutputMode) -> i32 {
    match cmd {
        SkillsCommand::Install { target, root, no_agents_md, force } => match install_into(root, Some(target), !*no_agents_md, *force) {
            Ok(outcome) => {
                match mode {
                    OutputMode::Json => {
                        output::print_json(&SkillsInstallOutput {
                            ok: true,
                            command: "skills install",
                            targets: outcome.targets.iter().map(|p| p.display().to_string()).collect(),
                            skills: outcome.skills,
                            files_written: outcome.files_written.iter().map(|p| p.display().to_string()).collect(),
                            agents_md: outcome.agents_md.as_str(),
                            agents_md_path: outcome.agents_md_path.map(|p| p.display().to_string()),
                            claude_md: (outcome.claude_md != AgentsMdStatus::Disabled).then_some(outcome.claude_md.as_str()),
                            claude_md_path: outcome.claude_md_path.map(|p| p.display().to_string()),
                            gemini_md: (outcome.gemini_md != AgentsMdStatus::Disabled).then_some(outcome.gemini_md.as_str()),
                            gemini_md_path: outcome.gemini_md_path.map(|p| p.display().to_string()),
                        });
                    }
                    OutputMode::Human => {
                        let target_list = outcome.targets.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
                        println!(
                            "Installed {} skills ({} files) to {}",
                            outcome.skills.len(),
                            outcome.files_written.len(),
                            target_list
                        );
                        for (status, path_opt) in [
                            (outcome.agents_md, &outcome.agents_md_path),
                            (outcome.claude_md, &outcome.claude_md_path),
                            (outcome.gemini_md, &outcome.gemini_md_path),
                        ] {
                            match status {
                                AgentsMdStatus::Written => {
                                    if let Some(p) = path_opt {
                                        println!("Wrote {}", p.display());
                                    }
                                }
                                AgentsMdStatus::Overwritten => {
                                    if let Some(p) = path_opt {
                                        println!("Overwrote {}", p.display());
                                    }
                                }
                                AgentsMdStatus::SkippedExisting => {
                                    if let Some(p) = path_opt {
                                        println!("Kept existing {} (pass --force to overwrite)", p.display());
                                    }
                                }
                                AgentsMdStatus::Disabled => {}
                            }
                        }
                    }
                }
                0
            }
            Err(err) => {
                output::print_error(mode, "skills install", &err);
                1
            }
        },
    }
}
