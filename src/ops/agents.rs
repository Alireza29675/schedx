//! Agent profiles: which programs prompt jobs can use.

use anyhow::Result;
use serde::Serialize;

use crate::engine::lock::FileLock;
use crate::fail;
use crate::model::config::AgentProfile;
use crate::store::config::{load_config, update_config};
use crate::store::paths;
use crate::util::detect::KNOWN_CLI_AGENTS;
use crate::util::{exe, redact};

#[derive(Debug, Serialize)]
pub struct AgentView {
    pub name: String,
    pub bin: String,
    pub args: Vec<String>,
    pub prompt_stdin: bool,
    pub is_default: bool,
    /// Whether the program can be found right now.
    pub available: bool,
}

pub fn list() -> Result<Vec<AgentView>> {
    let config = load_config()?;
    Ok(config
        .agents
        .iter()
        .map(|(name, profile)| AgentView {
            name: name.clone(),
            bin: profile.bin.clone(),
            args: redact::redact_args(&profile.args),
            prompt_stdin: profile.prompt_stdin,
            is_default: config.default_agent.as_ref() == Some(name),
            available: exe::is_on_path(&profile.bin),
        })
        .collect())
}

/// Add or replace a profile. The first one becomes the default.
pub fn add(name: &str, profile: AgentProfile) -> Result<()> {
    if name.trim().is_empty() || profile.bin.trim().is_empty() {
        fail!(Usage, "An agent needs a name and a program.");
    }
    paths::ensure_dirs()?;
    let _lock = FileLock::state()?;
    update_config(|config| {
        config.agents.insert(name.to_string(), profile);
        config.default_agent.get_or_insert_with(|| name.to_string());
        Ok(())
    })?;
    Ok(())
}

pub fn remove(name: &str) -> Result<()> {
    let _lock = FileLock::state()?;
    update_config(|config| {
        if config.agents.remove(name).is_none() {
            fail!(NotFound, "Agent '{name}' not found.");
        }
        if config.default_agent.as_deref() == Some(name) {
            config.default_agent = None;
        }
        Ok(())
    })?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectStatus {
    Added,
    Updated,
    AlreadyRegistered,
    NotFound,
}

#[derive(Debug, Serialize)]
pub struct DetectedAgent {
    pub name: &'static str,
    pub description: &'static str,
    pub status: DetectStatus,
}

#[derive(Debug, Serialize)]
pub struct Detection {
    pub agents: Vec<DetectedAgent>,
    pub default_agent: Option<String>,
}

/// Register the known agents that are installed. Existing profiles stay as
/// they are unless `force` is set. The first agent becomes the default when
/// there is none yet.
pub fn detect(force: bool) -> Result<Detection> {
    paths::ensure_dirs()?;
    let _lock = FileLock::state()?;
    let mut agents = Vec::new();
    let config = update_config(|config| {
        for known in KNOWN_CLI_AGENTS {
            let registered = config.agents.contains_key(known.name);
            let status = match (exe::is_on_path(known.name), registered) {
                (false, _) => DetectStatus::NotFound,
                (true, true) if !force => DetectStatus::AlreadyRegistered,
                (true, true) => DetectStatus::Updated,
                (true, false) => DetectStatus::Added,
            };
            if matches!(status, DetectStatus::Added | DetectStatus::Updated) {
                config
                    .agents
                    .insert(known.name.to_string(), known.to_profile());
            }
            if status != DetectStatus::NotFound {
                config
                    .default_agent
                    .get_or_insert_with(|| known.name.to_string());
            }
            agents.push(DetectedAgent {
                name: known.name,
                description: known.description,
                status,
            });
        }
        Ok(())
    })?;
    Ok(Detection {
        agents,
        default_agent: config.default_agent,
    })
}
