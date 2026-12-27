//! Starting, stopping, and looking at runs.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use chrono::Utc;

use super::jobs;
use crate::engine::executor::{self, RunRequest};
use crate::engine::lock::FileLock;
use crate::engine::{logger, process};
use crate::fail;
use crate::model::job::Job;
use crate::model::run_record::{RunRecord, RunStatus, Trigger};
use crate::store::running::{self, RunningJob};
use crate::store::{history, paths};
use crate::util::id::new_run_id;

/// Long enough for the polite kill (5 s) and the bookkeeping after it.
const STOP_PATIENCE: Duration = Duration::from_secs(10);

/// Run a job here and now, echoing its output to stdout.
pub fn run_in_foreground(job: &Job, echo: bool) -> Result<RunRecord> {
    paths::ensure_dirs()?;
    process::catch_stop_signals();
    let run_id = new_run_id();
    let record = executor::execute(&RunRequest {
        job_id: &job.id,
        run_id: &run_id,
        trigger: Trigger::Manual,
        scheduled_for: Utc::now(),
        attended: true,
        echo,
    })?;
    Ok(record.expect("manual runs always produce a record"))
}

/// Start a run in the background and return its id.
pub fn start(job: &Job) -> Result<String> {
    paths::ensure_dirs()?;
    if FileLock::is_job_locked(&job.id) {
        fail!(Busy, "'{}' is already running.", job.display_name());
    }
    let run_id = new_run_id();
    process::spawn_detached(&[
        "_exec",
        &job.id,
        "--scheduled-for",
        &Utc::now().to_rfc3339(),
        "--trigger",
        "manual",
        "--run-id",
        &run_id,
    ])?;
    Ok(run_id)
}

/// Stop the run in progress and wait until it is gone.
pub fn stop(id_or_name: &str) -> Result<RunningJob> {
    let job = jobs::find(id_or_name)?;
    let Some(mut run) = running::get(&job.id) else {
        fail!(Usage, "'{}' is not running.", job.display_name());
    };
    // The mark tells the runner that this is a person's wish, not a crash.
    run.stop_requested = true;
    running::save(&run)?;
    process::request_stop(run.pid)?;

    let deadline = Instant::now() + STOP_PATIENCE;
    while FileLock::is_job_locked(&job.id) {
        if Instant::now() >= deadline {
            fail!(
                Internal,
                "'{}' (process {}) did not stop within {} seconds.",
                job.display_name(),
                run.pid,
                STOP_PATIENCE.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(run)
}

/// The run whose log answers "what happened last?": the one in progress,
/// else the latest that actually ran. `on_failure` runs do not count.
pub fn latest_with_log(job: &Job) -> Result<Option<String>> {
    if let Some(run) = running::get(&job.id) {
        return Ok(Some(run.run_id));
    }
    let latest = history::load_records(Some(&job.id), None)?
        .into_iter()
        .find(|r| {
            r.trigger != Trigger::Fallback
                && r.status != RunStatus::SkippedOverlap
                && !r.log_path.is_empty()
        });
    Ok(latest.map(|r| r.run_id))
}

/// Path of a run's log, making sure that it exists.
pub fn log_path(job_id: &str, run_id: &str) -> Result<PathBuf> {
    let path = logger::run_log_path(job_id, run_id)?;
    if !path.exists() {
        fail!(
            NotFound,
            "There is no log for run {run_id}. Logs are kept for a limited time (config log_retention_days)."
        );
    }
    Ok(path)
}
