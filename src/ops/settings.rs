//! The settings in `config.json`, as a table: what exists, what it means,
//! and which values are allowed.

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Map, Value};

use super::job_input::validate_command;
use crate::engine::lock::FileLock;
use crate::fail;
use crate::model::config::AppConfig;
use crate::store::config::{load_config, update_config};
use crate::store::paths;
use crate::util::redact::redact_command;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Integer {
        min: u64,
        max: u64,
    },
    Boolean,
    /// Free text that may be unset.
    Text,
    Choice {
        options: &'static [&'static str],
    },
}

#[derive(Debug, Serialize)]
pub struct Setting {
    pub key: &'static str,
    pub kind: Kind,
    pub description: &'static str,
}

const fn integer(key: &'static str, min: u64, max: u64, description: &'static str) -> Setting {
    Setting {
        key,
        kind: Kind::Integer { min, max },
        description,
    }
}

pub const SETTINGS: &[Setting] = &[
    integer(
        "default_timeout_seconds",
        0,
        31_536_000,
        "Time limit of jobs that do not set their own (0 = none)",
    ),
    Setting {
        key: "default_agent",
        kind: Kind::Text,
        description: "Agent for prompt jobs that do not name one",
    },
    Setting {
        key: "on_failure",
        kind: Kind::Text,
        description: "Command to run when any job fails, unless the job has its own",
    },
    Setting {
        key: "on_failure_shell",
        kind: Kind::Boolean,
        description: "Run the on_failure command in a shell",
    },
    integer(
        "max_concurrent_fallbacks",
        1,
        100,
        "How many on_failure commands may run at once",
    ),
    integer(
        "consecutive_failure_threshold",
        0,
        1_000,
        "Failures in a row before a job is reported as broken (0 = never)",
    ),
    integer(
        "archive_after_hours",
        0,
        8_760,
        "Hours until a completed one-shot is archived (0 = never)",
    ),
    integer("log_retention_days", 1, 3_650, "Days to keep run logs"),
    integer(
        "history_retention_days",
        1,
        3_650,
        "Days to keep run history",
    ),
    integer(
        "max_log_mb",
        1,
        1_024,
        "Largest log per run in MB; the end is kept",
    ),
    integer(
        "backup_count",
        1,
        1_000,
        "Snapshots of the job definitions to keep",
    ),
    Setting {
        key: "allow_insecure_http",
        kind: Kind::Boolean,
        description: "Allow webhooks over plain http://",
    },
    Setting {
        key: "backend",
        kind: Kind::Choice {
            options: &["auto", "systemd", "launchd", "none"],
        },
        description: "System scheduler to use",
    },
];

fn find(key: &str) -> Result<&'static Setting> {
    let Some(setting) = SETTINGS.iter().find(|s| s.key == key) else {
        let keys: Vec<&str> = SETTINGS.iter().map(|s| s.key).collect();
        fail!(
            Usage,
            "Unknown config key '{key}'.\nValid keys: {}",
            keys.join(", ")
        );
    };
    Ok(setting)
}

/// A setting with its current value, secrets hidden; `null` means unset.
#[derive(Debug, Serialize)]
pub struct CurrentSetting {
    #[serde(flatten)]
    pub setting: &'static Setting,
    pub value: Value,
}

pub fn all() -> Result<Vec<CurrentSetting>> {
    let config = to_map(&load_config()?)?;
    Ok(SETTINGS
        .iter()
        .map(|setting| CurrentSetting {
            setting,
            value: value_in(&config, setting),
        })
        .collect())
}

pub fn get(key: &str) -> Result<Value> {
    let setting = find(key)?;
    let config = to_map(&load_config()?)?;
    Ok(value_in(&config, setting))
}

fn value_in(config: &Map<String, Value>, setting: &Setting) -> Value {
    match config.get(setting.key) {
        Some(Value::String(text)) => redact_command(text).into(),
        Some(value) => value.clone(),
        // Serialization leaves out what is false or unset.
        None if matches!(setting.kind, Kind::Boolean) => false.into(),
        None => Value::Null,
    }
}

/// Set a value given as text. `None` goes back to the default.
pub fn set(key: &str, value: Option<&str>) -> Result<Value> {
    let setting = find(key)?;
    let parsed = value
        .filter(|text| !text.trim().is_empty())
        .map(|text| parse(setting, text.trim()))
        .transpose()?;

    paths::ensure_dirs()?;
    let _lock = FileLock::state()?;
    update_config(|config| {
        let mut map = to_map(config)?;
        match parsed {
            Some(value) => map.insert(key.to_string(), value),
            None => map.remove(key),
        };
        *config = serde_json::from_value(Value::Object(map)).context("invalid configuration")?;
        validate(key, config)
    })?;
    get(key)
}

fn to_map(config: &AppConfig) -> Result<Map<String, Value>> {
    match serde_json::to_value(config)? {
        Value::Object(map) => Ok(map),
        _ => unreachable!("the configuration is a struct"),
    }
}

fn parse(setting: &Setting, text: &str) -> Result<Value> {
    let key = setting.key;
    match setting.kind {
        Kind::Integer { min, max } => match text.parse::<u64>() {
            Ok(n) if (min..=max).contains(&n) => Ok(n.into()),
            _ => fail!(Usage, "{key} must be a whole number from {min} to {max}."),
        },
        Kind::Boolean => match text.to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Ok(true.into()),
            "false" | "no" | "off" | "0" => Ok(false.into()),
            _ => fail!(Usage, "'{text}' is not a valid boolean. Use true or false."),
        },
        Kind::Text => Ok(text.into()),
        Kind::Choice { options } if options.contains(&text) => Ok(text.into()),
        Kind::Choice { options } => fail!(Usage, "{key} must be one of: {}.", options.join(", ")),
    }
}

/// Checks that involve more than the value itself.
fn validate(key: &str, config: &AppConfig) -> Result<()> {
    match (key, &config.default_agent, &config.on_failure) {
        ("default_agent", Some(agent), _) if !config.agents.contains_key(agent) => {
            let known: Vec<&str> = config.agents.keys().map(String::as_str).collect();
            fail!(
                Usage,
                "Agent '{agent}' is not configured. {}",
                if known.is_empty() {
                    "Run: schedx agent detect".to_string()
                } else {
                    format!("Configured agents: {}", known.join(", "))
                }
            )
        }
        // Setting the command and shell mode takes two steps, so only the
        // second one can tell whether they fit together.
        ("on_failure_shell", _, Some(command)) => {
            validate_command("on_failure command", command, config.on_failure_shell)
        }
        _ => Ok(()),
    }
}
