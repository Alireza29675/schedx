//! Commands that outlive their runner.
//!
//! A command runs in a process group of its own. When only the runner is
//! killed (`kill -9`, out of memory), its job lock is released while the
//! command carries on. It is remembered here, so that it can be ended before
//! the job runs again.

use std::fs;
use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::process;
use crate::store::{atomic, paths};

#[derive(Serialize, Deserialize)]
struct Command {
    pid: u32,
    /// Tells this process from a later one with the same id.
    started: Option<String>,
}

/// Note the command that a run has started.
pub fn remember(job_id: &str, pid: u32) -> Result<()> {
    let command = Command {
        pid,
        started: process::start_mark(pid),
    };
    atomic::atomic_write_json(&file(job_id)?, &command)
}

/// The run has ended in good order.
pub fn forget(job_id: &str) {
    if let Ok(path) = file(job_id) {
        fs::remove_file(path).ok();
    }
}

/// End what a dead runner has left behind. Only for jobs that do not run.
pub fn end(job_id: &str) {
    let command = file(job_id)
        .ok()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|data| serde_json::from_str::<Command>(&data).ok());
    if let Some(command) = command {
        // A process id is not given out again while its group exists, so a
        // group without its leader is still ours.
        let current = process::start_mark(command.pid);
        if current.is_none() || current == command.started {
            process::end_group(command.pid, || ());
        }
    }
    forget(job_id);
}

fn file(job_id: &str) -> Result<PathBuf> {
    Ok(paths::running_dir()?.join(format!("{job_id}.command.json")))
}
