//! What a job should be, as opposed to what happened to it so far.
//!
//! Creating, editing, and `schedx up` all go through this type, so a job
//! means the same thing whichever way it was defined.

use std::collections::BTreeMap;

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::action::Action;
use super::job::{DEFAULT_RETRY_DELAY_SECONDS, Job, JobStatus};
use crate::schedule::parser::parse_schedule;

/// The definition of a job. Also stored in manifest state files as the spec
/// that was last applied, so drift detection is a plain comparison.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobSpec {
    /// The schedule as written by the user.
    pub schedule_input: String,
    pub action: Action,
    /// `None` = the configured default. Zero = no limit.
    pub timeout_seconds: Option<u64>,
    pub tags: Vec<String>,
    /// `Some(true)` = ensure paused, `Some(false)` = ensure active,
    /// `None` = leave it to the user.
    pub paused: Option<bool>,
    pub on_failure: Option<String>,
    pub on_failure_shell: bool,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub retries: u32,
    #[serde(default = "default_retry_delay")]
    pub retry_delay_seconds: u64,
}

fn default_retry_delay() -> u64 {
    DEFAULT_RETRY_DELAY_SECONDS
}

impl JobSpec {
    /// A spec with default settings.
    pub fn new(schedule_input: impl Into<String>, action: Action) -> Self {
        Self {
            schedule_input: schedule_input.into(),
            action,
            timeout_seconds: None,
            tags: Vec::new(),
            paused: None,
            on_failure: None,
            on_failure_shell: false,
            env: BTreeMap::new(),
            retries: 0,
            retry_delay_seconds: DEFAULT_RETRY_DELAY_SECONDS,
        }
    }

    /// The spec a live job currently follows.
    pub fn of(job: &Job) -> Self {
        Self {
            schedule_input: job.schedule_input.clone(),
            action: job.action.clone(),
            timeout_seconds: Some(job.timeout_seconds),
            tags: job.tags.clone(),
            paused: None,
            on_failure: job.on_failure.clone(),
            on_failure_shell: job.on_failure_shell,
            env: job.env.clone(),
            retries: job.retries,
            retry_delay_seconds: job.retry_delay_seconds,
        }
    }

    /// Does this describe the live job, status aside?
    pub fn describes(&self, job: &Job, default_timeout_seconds: u64) -> bool {
        let wanted = Self {
            paused: None,
            timeout_seconds: Some(self.timeout_seconds.unwrap_or(default_timeout_seconds)),
            ..self.clone()
        };
        wanted == Self::of(job)
    }

    /// Create a job from this spec.
    pub fn build(
        &self,
        id: String,
        name: Option<String>,
        default_timeout_seconds: u64,
        now: DateTime<Utc>,
    ) -> Result<Job> {
        let schedule = parse_schedule(&self.schedule_input, now)?;
        let mut job = Job::new(
            id,
            self.schedule_input.clone(),
            schedule,
            self.action.clone(),
            now,
        );
        job.name = name;
        self.apply_to(&mut job, default_timeout_seconds, now);
        Ok(job)
    }

    /// Bring everything but the schedule of a live job in line. A new
    /// schedule goes through [`JobSpec::reschedule`].
    pub fn apply_to(&self, job: &mut Job, default_timeout_seconds: u64, now: DateTime<Utc>) {
        job.action = self.action.clone();
        job.timeout_seconds = self.timeout_seconds.unwrap_or(default_timeout_seconds);
        job.tags.clone_from(&self.tags);
        job.on_failure.clone_from(&self.on_failure);
        job.on_failure_shell = self.on_failure_shell;
        job.env.clone_from(&self.env);
        job.retries = self.retries;
        job.retry_delay_seconds = self.retry_delay_seconds;
        job.updated_at = now;
        match self.paused {
            Some(true) => job.status = JobStatus::Paused,
            Some(false) if job.status == JobStatus::Paused => job.resume(now),
            Some(false) => job.status = JobStatus::Active,
            None => {}
        }
    }

    /// Put a live job on this spec's schedule, counting from now. A finished
    /// job comes back to life, since it has something to do again.
    pub fn reschedule(&self, job: &mut Job, now: DateTime<Utc>) -> Result<()> {
        let schedule = parse_schedule(&self.schedule_input, now)?;
        job.last_scheduled_at = (!schedule.is_one_shot()).then_some(now);
        job.schedule = schedule;
        job.schedule_input.clone_from(&self.schedule_input);
        job.skip_remaining = 0;
        job.lost_runs = 0;
        job.updated_at = now;
        if matches!(job.status, JobStatus::Completed | JobStatus::Archived) {
            job.status = JobStatus::Active;
            job.completed_at = None;
        }
        Ok(())
    }
}
