use anyhow::Result;

use crate::cli::AgentCommands;
use crate::model::config::AgentProfile;
use crate::ops::agents::{self, DetectStatus, Detection};
use crate::ops::settings;
use crate::output::emit;
use crate::output::table::Table;

pub fn execute(command: AgentCommands, json: bool) -> Result<()> {
    match command {
        AgentCommands::Add {
            name,
            bin,
            arg,
            prompt_stdin,
        } => {
            let profile = AgentProfile {
                bin,
                args: arg,
                prompt_stdin,
            };
            agents::add(&name, profile)?;
            done(json, &name, &format!("Added agent '{name}'."))
        }
        AgentCommands::Rm { name } => {
            agents::remove(&name)?;
            done(json, &name, &format!("Removed agent '{name}'."))
        }
        AgentCommands::Default { name } => {
            settings::set("default_agent", Some(&name))?;
            done(json, &name, &format!("The default agent is now '{name}'."))
        }
        AgentCommands::List => list(json),
        AgentCommands::Detect { force } => {
            let detection = agents::detect(force)?;
            emit(json, &detection, || detection_text(&detection))
        }
    }
}

fn done(json: bool, name: &str, message: &str) -> Result<()> {
    emit(json, &serde_json::json!({ "agent": name }), || {
        message.to_string()
    })
}

fn list(json: bool) -> Result<()> {
    let agents = agents::list()?;
    emit(json, &agents, || {
        if agents.is_empty() {
            return "No agents yet. Find installed ones: schedx agent detect".to_string();
        }
        let mut table = Table::new(&[("NAME", 24), ("COMMAND", 70), ("", 20)]);
        for agent in &agents {
            let mut notes = Vec::new();
            if agent.is_default {
                notes.push("default");
            }
            if !agent.available {
                notes.push("not found");
            }
            table.row(vec![
                agent.name.clone(),
                format!("{} {}", agent.bin, agent.args.join(" ")),
                notes.join(", "),
            ]);
        }
        table.render()
    })
}

pub fn detection_text(detection: &Detection) -> String {
    let mut lines = vec!["Agents for prompt jobs:".to_string()];
    for agent in &detection.agents {
        let (symbol, status) = match agent.status {
            DetectStatus::Added => ("+", "added"),
            DetectStatus::Updated => ("↻", "updated"),
            DetectStatus::AlreadyRegistered => ("✓", "already registered"),
            DetectStatus::NotFound => ("–", "not installed"),
        };
        lines.push(format!("  {symbol} {:<26} {status}", agent.description));
    }
    lines.push(match &detection.default_agent {
        Some(name) => format!("Default agent: {name}"),
        None => "Install one of them to schedule prompts.".to_string(),
    });
    lines.join("\n")
}
