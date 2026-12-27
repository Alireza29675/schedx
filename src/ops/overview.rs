//! The state of everything at a glance, for `status` and the dashboard.

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

use super::health::is_failing;
use crate::model::job::{Job, JobState, JobStatus};
use crate::model::run_record::{RunRecord, RunStatus, Trigger};
use crate::schedule::occurrence::upcoming;
use crate::store::config::load_config_or_default;
use crate::store::running::{self, RunningJob};
use crate::store::{heartbeat, history, state};

const MAX_UPCOMING: usize = 10;

#[derive(Debug, Serialize)]
pub struct Overview {
    pub now: DateTime<Utc>,
    pub scheduler: Option<SchedulerState>,
    pub jobs: JobCounts,
    pub last_24h: RunCounts,
    pub running: Vec<RunningView>,
    pub upcoming: Vec<UpcomingRun>,
    pub failing: Vec<FailingJob>,
}

#[derive(Debug, Serialize)]
pub struct SchedulerState {
    pub alive: bool,
    pub last_tick_at: DateTime<Utc>,
    pub source: String,
    pub version: String,
}

#[derive(Debug, Default, Serialize)]
pub struct JobCounts {
    pub total: usize,
    pub active: usize,
    pub paused: usize,
    pub completed: usize,
    pub archived: usize,
}

/// Runs that were carried out; skipped ones and `on_failure` runs are not
/// the jobs' own.
#[derive(Debug, Default, Serialize)]
pub struct RunCounts {
    pub finished: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub skipped: usize,
}

impl RunCounts {
    pub fn of<'a>(records: impl IntoIterator<Item = &'a RunRecord>) -> Self {
        let mut counts = Self::default();
        for record in records {
            if record.trigger == Trigger::Fallback {
                continue;
            }
            match record.status {
                RunStatus::SkippedOverlap => {
                    counts.skipped += 1;
                    continue;
                }
                RunStatus::Success => counts.succeeded += 1,
                status if status.is_failure() => counts.failed += 1,
                _ => {}
            }
            counts.finished += 1;
        }
        counts
    }
}

#[derive(Debug, Serialize)]
pub struct RunningView {
    pub job_name: String,
    #[serde(flatten)]
    pub run: RunningJob,
}

#[derive(Debug, Serialize)]
pub struct UpcomingRun {
    pub job_id: String,
    pub job_name: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct FailingJob {
    pub job_id: String,
    pub job_name: String,
    pub consecutive_failures: u32,
    pub error_message: Option<String>,
}

pub fn load(now: DateTime<Utc>) -> Result<Overview> {
    let day_ago = now - Duration::hours(24);
    let records = history::load_since(day_ago)?;
    from_records(now, &records)
}

/// Build the overview from the records of (at least) the last 24 hours.
pub fn from_records(now: DateTime<Utc>, records: &[RunRecord]) -> Result<Overview> {
    let jobs = state::load_state()?;
    let config = load_config_or_default();
    let day_ago = now - Duration::hours(24);
    let failing = jobs
        .jobs
        .values()
        .filter(|job| is_failing(job, &config))
        .map(|job| FailingJob {
            job_id: job.id.clone(),
            job_name: job.display_name().to_string(),
            consecutive_failures: job.consecutive_failures,
            error_message: job.last_run.as_ref().and_then(|r| r.error_message.clone()),
        })
        .collect();

    Ok(Overview {
        now,
        scheduler: scheduler_state(now),
        last_24h: RunCounts::of(records.iter().filter(|r| r.finished_at >= day_ago)),
        running: running_now(&jobs),
        upcoming: upcoming_runs(&jobs, now),
        failing,
        jobs: count_jobs(&jobs),
    })
}

/// `None` when no scheduler has ever run.
pub fn scheduler_state(now: DateTime<Utc>) -> Option<SchedulerState> {
    heartbeat::load().map(|beat| SchedulerState {
        alive: beat.is_alive(now),
        last_tick_at: beat.last_tick_at,
        source: beat.source,
        version: beat.version,
    })
}

fn count_jobs(jobs: &JobState) -> JobCounts {
    let count = |status| {
        jobs.jobs
            .values()
            .filter(|job| job.status == status)
            .count()
    };
    JobCounts {
        total: jobs.jobs.len(),
        active: count(JobStatus::Active),
        paused: count(JobStatus::Paused),
        completed: count(JobStatus::Completed),
        archived: count(JobStatus::Archived),
    }
}

fn running_now(jobs: &JobState) -> Vec<RunningView> {
    running::all()
        .into_iter()
        .map(|run| RunningView {
            job_name: jobs
                .jobs
                .get(&run.job_id)
                .map_or(run.job_id.as_str(), Job::display_name)
                .to_string(),
            run,
        })
        .collect()
}

/// The next `count` times that a job will run.
pub fn next_runs(job: &Job, now: DateTime<Utc>, count: usize) -> Vec<DateTime<Utc>> {
    let Some(first) = job.next_run(now) else {
        return Vec::new();
    };
    let later = upcoming(&job.schedule, first, first, count.saturating_sub(1));
    std::iter::once(first).chain(later).collect()
}

/// Which jobs run next, each with its next run only: a frequent job would
/// hide all others.
fn upcoming_runs(jobs: &JobState, now: DateTime<Utc>) -> Vec<UpcomingRun> {
    let mut runs: Vec<UpcomingRun> = jobs
        .jobs
        .values()
        .filter_map(|job| {
            Some(UpcomingRun {
                job_id: job.id.clone(),
                job_name: job.display_name().to_string(),
                at: job.next_run(now)?,
            })
        })
        .collect();
    runs.sort_by_key(|run| run.at);
    runs.truncate(MAX_UPCOMING);
    runs
}
