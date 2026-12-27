use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::action::Action;
use super::run_record::LastRun;
use super::schedule::JobSchedule;

/// Job status lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Active,
    Paused,
    Completed,
    Archived,
}

impl std::fmt::Display for JobStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Active => write!(f, "active"),
            Self::Paused => write!(f, "paused"),
            Self::Completed => write!(f, "completed"),
            Self::Archived => write!(f, "archived"),
        }
    }
}

impl std::str::FromStr for JobStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "active" => Ok(Self::Active),
            "paused" => Ok(Self::Paused),
            "completed" => Ok(Self::Completed),
            "archived" => Ok(Self::Archived),
            other => Err(format!("unknown status: {other}")),
        }
    }
}

pub const CURRENT_SCHEMA_VERSION: u32 = 3;

/// A scheduled run that has been claimed by the dispatcher but not fully reconciled yet.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InFlightRun {
    pub run_id: String,
    pub scheduled_for: DateTime<Utc>,
    pub claimed_at: DateTime<Utc>,
}

/// A scheduled job definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub name: Option<String>,
    pub status: JobStatus,
    pub schedule_input: String,
    pub schedule: JobSchedule,
    pub action: Action,
    pub timeout_seconds: u64,
    #[serde(default)]
    pub tags: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_scheduled_at: Option<DateTime<Utc>>,
    pub last_run: Option<LastRun>,
    #[serde(default)]
    pub run_count: u64,
    /// Number of upcoming scheduled runs to skip (decremented by dispatcher).
    #[serde(default)]
    pub skip_remaining: u32,
    #[serde(default)]
    pub in_flight: Option<InFlightRun>,
    /// Command to run when this job fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_failure: Option<String>,
    /// Use shell execution for the failure command.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_failure_shell: bool,
    /// When a one-shot job completed (used for archive countdown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    /// Number of consecutive `failed/timeout/internal_error` runs since last success.
    #[serde(default)]
    pub consecutive_failures: u32,
    /// Runs in a row that ended without a result (crash, power loss).
    #[serde(default)]
    pub lost_runs: u32,
    /// Name of the declarative manifest that owns this job (`schedx up`).
    /// `None` for imperatively-added jobs, which `up`/`down` never touch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<String>,
    /// Extra environment variables for run and prompt actions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Extra attempts after a failed one, within the same run.
    #[serde(default)]
    pub retries: u32,
    /// Wait before the first retry; doubles with each further one.
    #[serde(default = "default_retry_delay")]
    pub retry_delay_seconds: u64,
}

pub const DEFAULT_RETRY_DELAY_SECONDS: u64 = 30;

/// A one-shot whose runs keep vanishing is tried this often.
const MAX_LOST_RUNS: u32 = 3;

fn default_retry_delay() -> u64 {
    DEFAULT_RETRY_DELAY_SECONDS
}

impl Job {
    /// A fresh active job with default settings.
    pub fn new(
        id: String,
        schedule_input: String,
        schedule: JobSchedule,
        action: Action,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            name: None,
            status: JobStatus::Active,
            schedule_input,
            schedule,
            action,
            timeout_seconds: 0,
            tags: Vec::new(),
            created_at: now,
            updated_at: now,
            last_scheduled_at: None,
            last_run: None,
            run_count: 0,
            skip_remaining: 0,
            in_flight: None,
            on_failure: None,
            on_failure_shell: false,
            completed_at: None,
            consecutive_failures: 0,
            lost_runs: 0,
            managed_by: None,
            env: BTreeMap::new(),
            retries: 0,
            retry_delay_seconds: DEFAULT_RETRY_DELAY_SECONDS,
        }
    }

    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }

    pub fn is_one_shot(&self) -> bool {
        self.schedule.is_one_shot()
    }

    /// Continue a paused job. Runs missed in the meantime are not made up
    /// for, except that a one-shot still has its only run.
    pub fn resume(&mut self, now: DateTime<Utc>) {
        self.status = JobStatus::Active;
        if !self.is_one_shot() {
            self.last_scheduled_at = Some(now);
        }
    }

    /// Count a run that vanished. Is a one-shot worth another try?
    pub fn may_retry_lost_run(&mut self) -> bool {
        self.lost_runs = self.lost_runs.saturating_add(1);
        self.lost_runs < MAX_LOST_RUNS
    }
}

/// Top-level state file schema.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobState {
    pub schema_version: u32,
    pub jobs: BTreeMap<String, Job>,
}

impl Default for JobState {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            jobs: BTreeMap::new(),
        }
    }
}
