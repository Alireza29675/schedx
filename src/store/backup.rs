//! Snapshots of the job definitions, newest last.
//!
//! A snapshot is taken after every change a person (or manifest) makes —
//! not after every run, which would rotate useful history out within
//! minutes. The newest one always equals the current definitions, so
//! `schedx doctor --fix` can restore a damaged `jobs.json` without loss.

use std::fs;
use std::path::PathBuf;

use anyhow::Result;
use chrono::Utc;

use super::atomic::atomic_write_json;
use super::paths;
use crate::model::job::JobState;

const PREFIX: &str = "jobs-";

pub fn create_snapshot(state: &JobState, keep: usize) -> Result<()> {
    let name = format!(
        "{PREFIX}{}.json",
        Utc::now().format("%Y-%m-%dT%H-%M-%S%.6fZ")
    );
    atomic_write_json(&paths::backups_dir()?.join(name), state)?;

    let mut snapshots = list_snapshots()?;
    let excess = snapshots.len().saturating_sub(keep.max(1));
    for old in snapshots.drain(..excess) {
        fs::remove_file(old).ok();
    }
    Ok(())
}

/// The newest snapshot that still parses.
pub fn latest_valid_snapshot() -> Result<Option<(PathBuf, JobState)>> {
    for path in list_snapshots()?.into_iter().rev() {
        let parsed = fs::read_to_string(&path)
            .ok()
            .and_then(|data| serde_json::from_str::<JobState>(&data).ok());
        if let Some(state) = parsed {
            return Ok(Some((path, state)));
        }
    }
    Ok(None)
}

/// Snapshots in chronological order.
fn list_snapshots() -> Result<Vec<PathBuf>> {
    let dir = paths::backups_dir()?;
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "json")
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(PREFIX))
        })
        .collect();
    files.sort();
    Ok(files)
}
