use anyhow::Result;

use super::agent::detection_text;
use crate::ops::agents;
use crate::ops::skills::{self, Selection, Skill, SkillStatus};
use crate::output::emit;

pub struct SetupArgs<'a> {
    pub agent: Option<&'a str>,
    pub all: bool,
    pub force: bool,
    pub dry_run: bool,
}

/// Install the skill and register the agents for prompt jobs.
pub fn install(args: &SetupArgs, json: bool) -> Result<()> {
    let selection = match args.agent {
        Some(name) => Selection::One(name),
        None if args.all => Selection::All,
        None => Selection::Detected,
    };
    let skills = skills::install(&selection, args.force, args.dry_run)?;
    let detection = if args.dry_run {
        None
    } else {
        Some(agents::detect(args.force)?)
    };

    let mut value = serde_json::json!({ "skills": skills });
    if let Some(detection) = &detection {
        value["agents"] = serde_json::to_value(&detection.agents)?;
        value["default_agent"] = serde_json::to_value(&detection.default_agent)?;
    }
    emit(json, &value, || {
        let mut text = skills_text(&skills);
        if skills.iter().all(|s| s.status == SkillStatus::NotDetected) {
            text.push_str("\nInstall it anyway: schedx setup --all, or --agent <name>");
        }
        if let Some(detection) = &detection {
            text.push_str("\n\n");
            text.push_str(&detection_text(detection));
        }
        text
    })
}

pub fn list(json: bool) -> Result<()> {
    let skills = skills::list()?;
    emit(json, &skills, || skills_text(&skills))
}

fn skills_text(skills: &[Skill]) -> String {
    let mut lines = vec!["schedx skill:".to_string()];
    lines.extend(skills.iter().map(|skill| {
        let (symbol, status) = match skill.status {
            SkillStatus::Installed => ("+", "installed"),
            SkillStatus::Updated => ("↻", "updated"),
            SkillStatus::AlreadyInstalled => ("✓", "installed"),
            SkillStatus::WouldInstall => ("+", "would install"),
            SkillStatus::NotInstalled => ("–", "not installed"),
            SkillStatus::Outdated => ("!", "outdated, run: schedx setup"),
            SkillStatus::NotDetected => ("–", "agent not found"),
        };
        let path = skill
            .path
            .as_ref()
            .map_or_else(String::new, |path| format!("  {}", path.display()));
        format!("  {symbol} {:<9} {status}{path}", skill.agent)
    }));
    if skills
        .iter()
        .any(|s| s.agent == "cursor" && s.status == SkillStatus::Installed)
    {
        lines.push("Cursor reads skills per project: repeat this in each project.".to_string());
    }
    lines.join("\n")
}
