//! User input for creating or changing a job, and all its validation.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::Deserialize;

use crate::engine::webhook;
use crate::fail;
use crate::model::action::{Action, HttpMethod};
use crate::model::spec::JobSpec;
use crate::util::redact::{PLACEHOLDER, redact_value};
use crate::util::shell::find_shell_syntax;

const MAX_COMMAND_LEN: usize = 32 * 1024;
const MAX_PROMPT_LEN: usize = 128 * 1024;
const MAX_NAME_LEN: usize = 128;
const MAX_TAGS: usize = 20;
const MAX_TAG_LEN: usize = 64;
const MAX_RETRIES: u32 = 20;

/// Every property of a job, all optional: what is absent keeps its default
/// (new job) or its current value (edit). An empty text clears a property.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JobInput {
    pub name: Option<String>,
    pub schedule: Option<String>,

    pub command: Option<String>,
    pub shell: Option<bool>,
    pub prompt: Option<String>,
    pub agent: Option<String>,
    /// For commands and prompts.
    pub workdir: Option<String>,
    pub url: Option<String>,
    pub method: Option<HttpMethod>,
    pub headers: Option<Vec<(String, String)>>,
    pub body: Option<String>,

    pub timeout_seconds: Option<u64>,
    pub tags: Option<Vec<String>>,
    pub env: Option<BTreeMap<String, String>>,
    pub retries: Option<u32>,
    pub retry_delay_seconds: Option<u64>,
    pub on_failure: Option<String>,
    pub on_failure_shell: Option<bool>,
}

impl JobInput {
    /// Build the spec of a new job.
    pub fn into_spec(mut self, allow_http: bool) -> Result<JobSpec> {
        let Some(schedule) = self.schedule.take() else {
            fail!(Usage, "A schedule is required, such as 'every 1h'.");
        };
        let action = match (self.command.take(), self.prompt.take(), self.url.take()) {
            (Some(command), None, None) => Action::Run {
                command,
                shell: false,
                workdir: None,
            },
            (None, Some(text), None) => Action::Prompt {
                text,
                agent: None,
                workdir: None,
            },
            (None, None, Some(url)) => Action::Webhook {
                url,
                method: HttpMethod::default(),
                headers: Vec::new(),
                body: None,
            },
            _ => fail!(
                Usage,
                "Exactly one action is required: a command (run), a prompt, or a webhook."
            ),
        };
        let mut spec = JobSpec::new(schedule, action);
        self.merge_into(&mut spec)?;
        validate(&spec, allow_http)?;
        Ok(spec)
    }

    /// Apply the given properties to an existing spec.
    pub fn change_spec(self, spec: &mut JobSpec, allow_http: bool) -> Result<()> {
        self.merge_into(spec)?;
        validate(spec, allow_http)
    }

    fn merge_into(self, spec: &mut JobSpec) -> Result<()> {
        let kind = spec.action.kind_str();
        match &mut spec.action {
            Action::Run {
                command,
                shell,
                workdir,
            } => {
                self.reject_webhook_fields(kind)?;
                self.reject_prompt_fields(kind)?;
                set(command, self.command);
                set(shell, self.shell);
                set_text(workdir, self.workdir);
            }
            Action::Prompt {
                text,
                agent,
                workdir,
            } => {
                self.reject_webhook_fields(kind)?;
                self.reject_command_fields(kind)?;
                set(text, self.prompt);
                set_text(agent, self.agent);
                set_text(workdir, self.workdir);
            }
            Action::Webhook {
                url,
                method,
                headers,
                body,
            } => {
                self.reject_command_fields(kind)?;
                self.reject_prompt_fields(kind)?;
                reject(self.workdir.is_some(), "workdir", kind)?;
                set(url, self.url);
                set(method, self.method);
                if let Some(mut new) = self.headers {
                    restore_secrets(&mut new, headers.clone())?;
                    *headers = new;
                }
                set_text(body, self.body);
            }
        }

        set(&mut spec.schedule_input, self.schedule);
        if let Some(seconds) = self.timeout_seconds {
            spec.timeout_seconds = Some(seconds);
        }
        set(&mut spec.tags, self.tags);
        if let Some(new) = self.env {
            let mut pairs: Vec<_> = new.into_iter().collect();
            restore_secrets(&mut pairs, spec.env.clone().into_iter().collect())?;
            spec.env = pairs.into_iter().collect();
        }
        set(&mut spec.retries, self.retries);
        set(&mut spec.retry_delay_seconds, self.retry_delay_seconds);
        set_text(&mut spec.on_failure, self.on_failure);
        if spec.on_failure.is_none() {
            if self.on_failure_shell == Some(true) {
                fail!(Usage, "'on_failure_shell' needs an on_failure command.");
            }
            spec.on_failure_shell = false;
        }
        set(&mut spec.on_failure_shell, self.on_failure_shell);
        Ok(())
    }

    fn reject_command_fields(&self, kind: &str) -> Result<()> {
        reject(self.command.is_some(), "run", kind)?;
        reject(self.shell == Some(true), "shell", kind)
    }

    fn reject_prompt_fields(&self, kind: &str) -> Result<()> {
        reject(self.prompt.is_some(), "prompt", kind)?;
        reject(self.agent.is_some(), "agent", kind)
    }

    fn reject_webhook_fields(&self, kind: &str) -> Result<()> {
        reject(self.url.is_some(), "webhook", kind)?;
        reject(self.method.is_some(), "method", kind)?;
        reject(self.headers.is_some(), "headers", kind)?;
        reject(self.body.is_some(), "body", kind)
    }
}

fn reject(given: bool, field: &str, kind: &str) -> Result<()> {
    if given {
        fail!(Usage, "'{field}' cannot be used with a {kind} job.");
    }
    Ok(())
}

fn set<T>(target: &mut T, value: Option<T>) {
    if let Some(value) = value {
        *target = value;
    }
}

/// Like [`set`], where an empty text clears the property.
fn set_text(target: &mut Option<String>, value: Option<String>) {
    if let Some(value) = value {
        *target = (!value.trim().is_empty()).then_some(value);
    }
}

/// Forms get values with their secrets hidden and send them back unchanged;
/// put the real values back in. A header may occur more than once, so each
/// current value is used once.
fn restore_secrets(
    pairs: &mut [(String, String)],
    mut current: Vec<(String, String)>,
) -> Result<()> {
    for (key, value) in pairs {
        if !value.contains(PLACEHOLDER) {
            continue;
        }
        let known = current
            .iter()
            .position(|(k, v)| k == key && redact_value(k, v) == *value);
        match known {
            Some(i) => *value = current.remove(i).1,
            None => fail!(Usage, "Enter the real value of '{key}'."),
        }
    }
    Ok(())
}

/// Validate a complete spec. The schedule is checked where it is applied,
/// because "in the past" depends on when that happens.
fn validate(spec: &JobSpec, allow_http: bool) -> Result<()> {
    match &spec.action {
        Action::Run { command, shell, .. } => validate_command("command", command, *shell)?,
        Action::Prompt { text, .. } => validate_text("prompt", text, MAX_PROMPT_LEN)?,
        Action::Webhook {
            url, headers, body, ..
        } => {
            validate_text("webhook URL", url, MAX_COMMAND_LEN)?;
            webhook::check_url(url, allow_http)?;
            for (key, value) in headers {
                validate_header(key, value)?;
            }
            if body
                .as_ref()
                .is_some_and(|b| b.len() > webhook::MAX_BODY_BYTES)
            {
                fail!(Usage, "The webhook body exceeds 1 MiB.");
            }
        }
    }
    if let Some(command) = &spec.on_failure {
        validate_command("on_failure command", command, spec.on_failure_shell)?;
    }
    if let Some(dir) = spec
        .action
        .workdir()
        .filter(|dir| !Path::new(dir).is_absolute())
    {
        fail!(
            Usage,
            "The working directory must be an absolute path: {dir}"
        );
    }
    validate_tags(&spec.tags)?;
    for key in spec.env.keys() {
        let valid = key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            fail!(Usage, "'{key}' is not a valid environment variable name.");
        }
    }
    if spec.retries > MAX_RETRIES {
        fail!(Usage, "At most {MAX_RETRIES} retries are allowed.");
    }
    Ok(())
}

fn validate_text(what: &str, text: &str, max: usize) -> Result<()> {
    if text.trim().is_empty() {
        fail!(Usage, "The {what} is empty.");
    }
    if text.len() > max {
        fail!(
            Usage,
            "The {what} exceeds the maximum length of {max} bytes."
        );
    }
    if text.contains(PLACEHOLDER) {
        fail!(
            Usage,
            "The {what} contains '{PLACEHOLDER}'. Enter the real value."
        );
    }
    Ok(())
}

pub fn validate_command(what: &str, command: &str, shell: bool) -> Result<()> {
    validate_text(what, command, MAX_COMMAND_LEN)?;
    if shell {
        return Ok(());
    }
    if let Some(syntax) = find_shell_syntax(command) {
        let flag = if what == "command" {
            "--shell, or 'shell: true' in a manifest"
        } else {
            "--on-failure-shell, or 'on_failure_shell: true' in a manifest"
        };
        fail!(
            Usage,
            "The {what} uses shell syntax ({syntax}), but would run without a shell.\n\
             Turn on shell mode ({flag}), or quote '{syntax}' if you mean it literally."
        );
    }
    if let Err(e) = shell_words::split(command) {
        fail!(Usage, "The {what} is not valid: {e}.");
    }
    Ok(())
}

fn validate_header(key: &str, value: &str) -> Result<()> {
    if key.parse::<ureq::http::HeaderName>().is_err() {
        fail!(Usage, "'{key}' is not a valid header name.");
    }
    if value.parse::<ureq::http::HeaderValue>().is_err() {
        fail!(Usage, "The value of header '{key}' is not valid.");
    }
    Ok(())
}

fn validate_tags(tags: &[String]) -> Result<()> {
    if tags.len() > MAX_TAGS {
        fail!(Usage, "At most {MAX_TAGS} tags per job are allowed.");
    }
    for tag in tags {
        if tag.trim().is_empty() || tag.chars().count() > MAX_TAG_LEN {
            fail!(
                Usage,
                "Tags must have 1 to {MAX_TAG_LEN} characters: '{tag}'"
            );
        }
    }
    Ok(())
}

pub fn validate_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.chars().count() > MAX_NAME_LEN {
        fail!(Usage, "Names must have 1 to {MAX_NAME_LEN} characters.");
    }
    if name.chars().any(char::is_control) {
        fail!(Usage, "Names cannot contain control characters.");
    }
    Ok(())
}

/// Parse `Key: Value`.
pub fn parse_header(input: &str) -> Result<(String, String)> {
    let Some((key, value)) = input.split_once(':') else {
        fail!(
            Usage,
            "'{input}' is not a header. Write it like 'Key: Value'."
        );
    };
    Ok((key.trim().to_string(), value.trim().to_string()))
}

/// Parse `KEY=value`.
pub fn parse_env(input: &str) -> Result<(String, String)> {
    let Some((key, value)) = input.split_once('=') else {
        fail!(
            Usage,
            "'{input}' is not a variable. Write it like KEY=value."
        );
    };
    Ok((key.trim().to_string(), value.to_string()))
}

/// Resolve a directory as typed: `~` is the home directory, and relative
/// paths start at `base`.
pub fn resolve_dir(input: &str, base: &Path) -> PathBuf {
    if let Some(home) = dirs::home_dir() {
        if input == "~" {
            return home;
        }
        if let Some(rest) = input.strip_prefix("~/") {
            return home.join(rest);
        }
    }
    let joined = base.join(input);
    joined.canonicalize().unwrap_or(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command_job() -> JobInput {
        JobInput {
            schedule: Some("every 1h".to_string()),
            command: Some("echo hi".to_string()),
            ..JobInput::default()
        }
    }

    #[test]
    fn needs_exactly_one_action() {
        let none = JobInput {
            command: None,
            ..command_job()
        };
        let two = JobInput {
            prompt: Some("hello".to_string()),
            ..command_job()
        };
        assert!(none.into_spec(false).is_err());
        assert!(two.into_spec(false).is_err());
        assert!(command_job().into_spec(false).is_ok());
    }

    #[test]
    fn refuses_properties_of_other_action_kinds() {
        let input = JobInput {
            body: Some("{}".to_string()),
            ..command_job()
        };
        let error = input.into_spec(false).unwrap_err().to_string();
        assert!(error.contains("'body' cannot be used with a run job"));
    }

    #[test]
    fn empty_text_clears_a_property() {
        let mut spec = JobInput {
            on_failure: Some("notify me".to_string()),
            workdir: Some("/tmp".to_string()),
            ..command_job()
        }
        .into_spec(false)
        .unwrap();
        JobInput {
            on_failure: Some(String::new()),
            workdir: Some(String::new()),
            ..JobInput::default()
        }
        .change_spec(&mut spec, false)
        .unwrap();
        assert_eq!(spec.on_failure, None);
        assert_eq!(spec.action.workdir(), None);
    }

    #[test]
    fn placeholders_keep_the_current_secret() {
        let mut spec = JobInput {
            schedule: Some("every 1h".to_string()),
            url: Some("https://example.com".to_string()),
            headers: Some(vec![("Authorization".into(), "Bearer s3cret".into())]),
            ..JobInput::default()
        }
        .into_spec(false)
        .unwrap();
        JobInput {
            headers: Some(vec![
                ("Authorization".into(), PLACEHOLDER.into()),
                ("X-New".into(), "1".into()),
            ]),
            ..JobInput::default()
        }
        .change_spec(&mut spec, false)
        .unwrap();
        let Action::Webhook { headers, .. } = &spec.action else {
            unreachable!()
        };
        assert_eq!(headers[0].1, "Bearer s3cret");

        let unknown = JobInput {
            headers: Some(vec![("X-Other".into(), PLACEHOLDER.into())]),
            ..JobInput::default()
        };
        assert!(unknown.change_spec(&mut spec, false).is_err());
    }

    #[test]
    fn shell_syntax_needs_shell_mode() {
        let piped = JobInput {
            command: Some("df -h | mail me".to_string()),
            ..command_job()
        };
        assert!(piped.clone().into_spec(false).is_err());
        let shell = JobInput {
            shell: Some(true),
            ..piped
        };
        assert!(shell.into_spec(false).is_ok());
    }
}
