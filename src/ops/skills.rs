//! Installing the schedx skill into AI agents, so that they know how to use
//! schedx.
//!
//! The landscape converged on one `SKILL.md` directory format, so every agent
//! gets the same two files; only the place differs.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Serialize;

use crate::fail;
use crate::util::exe;

const SKILL_VERSION: &str = env!("CARGO_PKG_VERSION");
const MARKER: &str = "<!-- schedx-skill v";

const FILES: [(&str, &str); 2] = [
    ("SKILL.md", include_str!("../../skills/schedx/SKILL.md")),
    (
        "reference.md",
        include_str!("../../skills/schedx/reference.md"),
    ),
];

const AGENTS: [&str; 5] = ["claude", "codex", "cursor", "gemini", "opencode"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillStatus {
    Installed,
    Updated,
    AlreadyInstalled,
    WouldInstall,
    NotInstalled,
    /// Installed by another version of schedx.
    Outdated,
    NotDetected,
}

#[derive(Debug, Serialize)]
pub struct Skill {
    pub agent: &'static str,
    pub path: Option<PathBuf>,
    pub status: SkillStatus,
}

pub enum Selection<'a> {
    Detected,
    All,
    One(&'a str),
}

/// Install the skill. Outdated copies are always brought up to date; `force`
/// overwrites current ones as well.
pub fn install(selection: &Selection, force: bool, dry_run: bool) -> Result<Vec<Skill>> {
    if let Selection::One(name) = selection {
        if !AGENTS.contains(name) {
            fail!(
                Usage,
                "Unknown agent '{name}'. Supported: {}",
                AGENTS.join(", ")
            );
        }
    }
    AGENTS
        .into_iter()
        .filter(|agent| !matches!(selection, Selection::One(name) if name != agent))
        .map(|agent| {
            if matches!(selection, Selection::Detected) && !is_detected(agent) {
                return Ok(Skill {
                    agent,
                    path: None,
                    status: SkillStatus::NotDetected,
                });
            }
            let dir = skill_dir(agent)?;
            let current = installed_status(&dir);
            let status = match current {
                SkillStatus::AlreadyInstalled if !force => SkillStatus::AlreadyInstalled,
                _ if dry_run => SkillStatus::WouldInstall,
                _ => {
                    write_files(&dir)?;
                    if current == SkillStatus::NotInstalled {
                        SkillStatus::Installed
                    } else {
                        SkillStatus::Updated
                    }
                }
            };
            Ok(Skill {
                agent,
                path: Some(dir),
                status,
            })
        })
        .collect()
}

/// What is installed for each supported agent.
pub fn list() -> Result<Vec<Skill>> {
    AGENTS
        .into_iter()
        .map(|agent| {
            let dir = skill_dir(agent)?;
            let status = installed_status(&dir);
            Ok(Skill {
                agent,
                path: (status != SkillStatus::NotInstalled).then_some(dir),
                status,
            })
        })
        .collect()
}

fn skill_dir(agent: &str) -> Result<PathBuf> {
    // Cursor reads skills per project; the others share or have a global place.
    if agent == "cursor" {
        let project = std::env::current_dir().context("could not determine current directory")?;
        return Ok(project.join(".cursor/skills/schedx"));
    }
    let home = dirs::home_dir().context("could not determine home directory")?;
    Ok(home.join(if agent == "claude" {
        ".claude/skills/schedx"
    } else {
        ".agents/skills/schedx"
    }))
}

fn is_detected(agent: &str) -> bool {
    exe::is_on_path(agent)
        || (agent == "cursor" && dirs::home_dir().is_some_and(|home| home.join(".cursor").exists()))
}

fn installed_status(dir: &Path) -> SkillStatus {
    let Ok(content) = fs::read_to_string(dir.join(FILES[0].0)) else {
        return SkillStatus::NotInstalled;
    };
    if content.contains(&format!("{MARKER}{SKILL_VERSION} -->")) {
        SkillStatus::AlreadyInstalled
    } else {
        SkillStatus::Outdated
    }
}

fn write_files(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
    for (name, content) in FILES {
        let path = dir.join(name);
        // The marker goes last: the format requires the YAML frontmatter at
        // the very top.
        fs::write(&path, format!("{content}\n{MARKER}{SKILL_VERSION} -->\n"))
            .with_context(|| format!("failed to write {}", path.display()))?;
    }
    Ok(())
}
