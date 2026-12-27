use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::atomic::atomic_write_json;
use super::{backup, paths};
use crate::engine::lock::FileLock;
use crate::model::job::{CURRENT_SCHEMA_VERSION, Job, JobState, JobStatus};
use crate::model::schedule::JobSchedule;
use crate::store::config::load_config_or_default;

/// Load the job state from disk. Returns default state if file does not exist.
pub fn load_state() -> Result<JobState> {
    let path = paths::jobs_file()?;
    if !path.exists() {
        return Ok(JobState::default());
    }
    match read_state(&path)? {
        Content::Jobs(state) => Ok(state),
        Content::Newer(version) => bail!(
            "{} was written by a newer schedx (schema {version}). Run 'schedx upgrade'.",
            path.display()
        ),
        Content::Damaged(e) => Err(e).with_context(|| {
            format!(
                "{} is damaged. Run 'schedx doctor --fix' to restore the last good snapshot",
                path.display()
            )
        }),
    }
}

/// Is there a `jobs.json` that makes no sense to any version of schedx?
pub fn is_damaged() -> Result<bool> {
    let path = paths::jobs_file()?;
    Ok(path.exists() && matches!(read_state(&path)?, Content::Damaged(_)))
}

/// What a file of job definitions turns out to hold.
pub enum Content {
    Jobs(JobState),
    /// The schema version of a newer schedx.
    Newer(u32),
    Damaged(serde_json::Error),
}

pub fn read_state(path: &Path) -> Result<Content> {
    #[derive(Deserialize)]
    struct Version {
        schema_version: u32,
    }

    let data = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    // The version comes first: a newer file may not parse as ours.
    if let Ok(Version { schema_version }) = serde_json::from_slice(&data) {
        if schema_version > CURRENT_SCHEMA_VERSION {
            return Ok(Content::Newer(schema_version));
        }
    }
    Ok(match serde_json::from_slice(&data) {
        Ok(state) => Content::Jobs(state),
        Err(e) => Content::Damaged(e),
    })
}

/// Save the job state atomically, snapshotting it when definitions changed.
/// The caller holds the state lock.
pub fn save_state(state: &JobState) -> Result<()> {
    let path = paths::jobs_file()?;
    let previous = load_state().ok();
    let mut normalized = state.clone();
    normalized.schema_version = CURRENT_SCHEMA_VERSION;
    atomic_write_json(&path, &normalized).context("failed to save job state")?;

    let changed = previous.is_none_or(|old| definitions(&old) != definitions(&normalized));
    if changed {
        let keep = load_config_or_default().backup_count as usize;
        if let Err(e) = backup::create_snapshot(&normalized, keep) {
            eprintln!("warning: could not snapshot job definitions: {e:#}");
        }
    }
    Ok(())
}

/// The parts of the state that people define, as opposed to what changes by
/// itself with every run.
fn definitions(state: &JobState) -> Vec<Option<String>> {
    state
        .jobs
        .values()
        .map(|job| {
            let mut job = job.clone();
            job.updated_at = job.created_at;
            job.last_scheduled_at = None;
            job.last_run = None;
            job.run_count = 0;
            job.skip_remaining = 0;
            job.in_flight = None;
            job.completed_at = None;
            job.consecutive_failures = 0;
            job.lost_runs = 0;
            serde_json::to_string(&job).ok()
        })
        .collect()
}

/// Load a single job by ID from state.
pub fn load_job(job_id: &str) -> Result<Option<Job>> {
    Ok(load_state()?.jobs.remove(job_id))
}

/// Load, modify, and save. The caller holds the state lock.
pub fn update_state<F>(f: F) -> Result<JobState>
where
    F: FnOnce(&mut JobState) -> Result<()>,
{
    let mut state = load_state()?;
    f(&mut state)?;
    save_state(&state)?;
    Ok(state)
}

/// What [`restore_damaged_state`] did.
pub struct Restored {
    pub jobs: usize,
    pub snapshot: Option<PathBuf>,
    pub damaged_copy: PathBuf,
}

/// Replace a damaged `jobs.json` with the newest good snapshot. The
/// damaged file is kept next to it. Runs missed since the snapshot are not
/// replayed, and one-shots that already ran stay done.
pub fn restore_damaged_state(now: DateTime<Utc>) -> Result<Restored> {
    let _lock = FileLock::state()?;
    let path = paths::jobs_file()?;
    let damaged_copy = path.with_file_name(format!(
        "jobs.damaged-{}.json",
        now.format("%Y%m%dT%H%M%SZ")
    ));
    fs::rename(&path, &damaged_copy)
        .with_context(|| format!("failed to set aside {}", path.display()))?;

    let (snapshot, mut state) = match backup::latest_valid_snapshot()? {
        Some((path, state)) => (Some(path), state),
        None => (None, JobState::default()),
    };
    let history = super::history::load_records(None, None)?;
    for job in state.jobs.values_mut() {
        job.in_flight = None;
        match job.schedule {
            JobSchedule::OneShot { fire_at } => {
                let ran = history
                    .iter()
                    .find(|r| r.job_id == job.id && r.scheduled_for == fire_at);
                if let (Some(record), JobStatus::Active) = (ran, job.status) {
                    job.status = JobStatus::Completed;
                    job.completed_at = Some(record.finished_at);
                    job.last_scheduled_at = Some(fire_at);
                }
            }
            _ => job.last_scheduled_at = Some(now),
        }
    }
    save_state(&state)?;
    Ok(Restored {
        jobs: state.jobs.len(),
        snapshot,
        damaged_copy,
    })
}
