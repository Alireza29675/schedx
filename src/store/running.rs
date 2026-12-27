//! Which runs are in progress right now.
//!
//! Each run leaves a small record while it holds its job lock. The lock is
//! the truth: a record without a held lock is debris from a crash.

use std::fs;

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::{atomic, paths};
use crate::engine::lock::FileLock;
use crate::model::run_record::Trigger;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunningJob {
    pub job_id: String,
    pub run_id: String,
    pub trigger: Trigger,
    pub started_at: DateTime<Utc>,
    pub pid: u32,
    #[serde(default)]
    pub stop_requested: bool,
}

pub fn save(running: &RunningJob) -> Result<()> {
    atomic::atomic_write_json(&file(&running.job_id)?, running)
}

pub fn clear(job_id: &str) {
    if let Ok(path) = file(job_id) {
        fs::remove_file(path).ok();
    }
}

/// The run in progress for a job, if there is one.
pub fn get(job_id: &str) -> Option<RunningJob> {
    let data = fs::read_to_string(file(job_id).ok()?).ok()?;
    let running = serde_json::from_str(&data).ok()?;
    FileLock::is_job_locked(job_id).then_some(running)
}

/// Every run in progress, oldest first.
pub fn all() -> Vec<RunningJob> {
    let Ok(entries) = paths::running_dir().and_then(|dir| Ok(fs::read_dir(dir)?)) else {
        return Vec::new();
    };
    let mut runs: Vec<RunningJob> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            get(path.file_stem()?.to_str()?)
        })
        .collect();
    runs.sort_by_key(|run| run.started_at);
    runs
}

fn file(job_id: &str) -> Result<std::path::PathBuf> {
    Ok(paths::running_dir()?.join(format!("{job_id}.json")))
}
