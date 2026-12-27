//! What `--json` and the dashboard API show. These field names are a public
//! interface. Secrets are redacted here, in one place.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::model::action::Action;
use crate::model::job::Job;
use crate::model::run_record::RunRecord;
use crate::output::time::format_datetime_with_relative;
use crate::schedule::describe::describe;
use crate::store::running::{self, RunningJob};
use crate::util::redact::{redact_command, redact_url, redact_value};

#[derive(Debug, Serialize)]
pub struct JobView {
    pub id: String,
    pub name: Option<String>,
    pub status: String,
    /// The run in progress, if any.
    pub running: Option<RunningJob>,
    /// The schedule as the user wrote it.
    pub schedule_input: String,
    /// The schedule in plain English.
    pub schedule: String,
    pub next_run: Option<DateTime<Utc>>,
    pub next_run_readable: Option<String>,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub action: ActionView,
    pub env: BTreeMap<String, String>,
    /// 0 = no limit.
    pub timeout_seconds: u64,
    pub retries: u32,
    pub retry_delay_seconds: u64,
    pub on_failure: Option<String>,
    pub on_failure_shell: bool,
    pub tags: Vec<String>,
    pub skip_remaining: u32,
    pub one_shot: bool,
    /// Declarative manifest that owns this job (`schedx up`), if any.
    pub managed_by: Option<String>,
    pub run_count: u64,
    pub consecutive_failures: u32,
    pub last_run_id: Option<String>,
    pub last_run_status: Option<String>,
    pub last_run_at: Option<DateTime<Utc>>,
    pub last_run_at_readable: Option<String>,
    pub last_run_error_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub created_at_readable: String,
    pub updated_at: DateTime<Utc>,
    pub updated_at_readable: String,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ActionView {
    Run {
        command: String,
        shell: bool,
        workdir: Option<String>,
    },
    Prompt {
        text: String,
        agent: Option<String>,
        workdir: Option<String>,
    },
    Webhook {
        url: String,
        method: String,
        headers: Vec<(String, String)>,
        body: Option<String>,
    },
}

impl ActionView {
    fn new(action: &Action) -> Self {
        match action.clone() {
            Action::Run {
                command,
                shell,
                workdir,
            } => Self::Run {
                command: redact_command(&command),
                shell,
                workdir,
            },
            Action::Prompt {
                text,
                agent,
                workdir,
            } => Self::Prompt {
                text,
                agent,
                workdir,
            },
            Action::Webhook {
                url,
                method,
                headers,
                body,
            } => Self::Webhook {
                url: redact_url(&url),
                method: method.to_string(),
                headers: redact_pairs(headers),
                body,
            },
        }
    }

    /// The gist on one line.
    pub fn summary(&self) -> String {
        match self {
            Self::Run { command, .. } => command.clone(),
            Self::Prompt { text, .. } => text.split_whitespace().collect::<Vec<_>>().join(" "),
            Self::Webhook { method, url, .. } => format!("{method} {url}"),
        }
    }
}

fn redact_pairs(pairs: impl IntoIterator<Item = (String, String)>) -> Vec<(String, String)> {
    pairs
        .into_iter()
        .map(|(key, value)| {
            let shown = redact_value(&key, &value);
            (key, shown)
        })
        .collect()
}

impl JobView {
    pub fn new(job: &Job, now: DateTime<Utc>) -> Self {
        let next_run = job.next_run(now);
        let last = job.last_run.as_ref();
        let readable = |time| format_datetime_with_relative(time, now);
        Self {
            id: job.id.clone(),
            name: job.name.clone(),
            status: job.status.to_string(),
            running: running::get(&job.id),
            schedule_input: job.schedule_input.clone(),
            schedule: describe(&job.schedule),
            next_run,
            next_run_readable: next_run.map(readable),
            kind: job.action.kind_str(),
            action: ActionView::new(&job.action),
            env: redact_pairs(job.env.clone()).into_iter().collect(),
            timeout_seconds: job.timeout_seconds,
            retries: job.retries,
            retry_delay_seconds: job.retry_delay_seconds,
            on_failure: job.on_failure.as_deref().map(redact_command),
            on_failure_shell: job.on_failure_shell,
            tags: job.tags.clone(),
            skip_remaining: job.skip_remaining,
            one_shot: job.is_one_shot(),
            managed_by: job.managed_by.clone(),
            run_count: job.run_count,
            consecutive_failures: job.consecutive_failures,
            last_run_id: last.map(|r| r.run_id.clone()),
            last_run_status: last.map(|r| r.status.to_string()),
            last_run_at: last.map(|r| r.finished_at),
            last_run_at_readable: last.map(|r| readable(r.finished_at)),
            last_run_error_message: last.and_then(|r| r.error_message.clone()),
            created_at: job.created_at,
            created_at_readable: readable(job.created_at),
            updated_at: job.updated_at,
            updated_at_readable: readable(job.updated_at),
        }
    }

    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RunView {
    pub run_id: String,
    pub job_id: String,
    pub job_name: Option<String>,
    pub trigger: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub error_message: Option<String>,
    pub attempts: u32,
    pub scheduled_for: DateTime<Utc>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub finished_at_readable: String,
    pub duration_ms: i64,
    pub has_log: bool,
    /// For `on_failure` runs: the run that failed.
    pub failed_run_id: Option<String>,
}

impl RunView {
    pub fn new(record: &RunRecord, now: DateTime<Utc>) -> Self {
        Self {
            run_id: record.run_id.clone(),
            job_id: record.job_id.clone(),
            job_name: record.job_name.clone(),
            trigger: record.trigger.to_string(),
            status: record.status.to_string(),
            exit_code: record.exit_code,
            error_message: record.error_message.clone(),
            attempts: record.attempts,
            scheduled_for: record.scheduled_for,
            started_at: record.started_at,
            finished_at: record.finished_at,
            finished_at_readable: format_datetime_with_relative(record.finished_at, now),
            duration_ms: record.duration_ms(),
            has_log: !record.log_path.is_empty(),
            failed_run_id: record.failed_run_id.clone(),
        }
    }
}
