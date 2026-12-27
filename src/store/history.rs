//! Run history: one JSON record per line, append-only, compacted by age.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::SystemTime;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

use super::{atomic, paths};
use crate::engine::lock::FileLock;
use crate::model::run_record::RunRecord;

/// Hard cap on kept records, whatever their age.
const MAX_RECORDS: usize = 100_000;

/// Append a run record to the history file.
pub fn append_record(record: &RunRecord) -> Result<()> {
    let _lock = FileLock::history()?;
    let path = paths::history_file()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut line = serde_json::to_string(record).context("failed to serialize run record")?;
    line.push('\n');

    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("failed to open history file: {}", path.display()))?;
    paths::set_file_permissions(&path)?;

    // A crash or full disk can leave a partial last line; without a newline
    // this record would be glued to it and both would be lost.
    if !ends_with_newline(&mut file)? {
        line.insert(0, '\n');
    }
    file.write_all(line.as_bytes())
        .context("failed to write history record")?;
    Ok(())
}

fn ends_with_newline(file: &mut File) -> Result<bool> {
    if file.metadata()?.len() == 0 {
        return Ok(true);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0u8];
    file.read_exact(&mut last)?;
    Ok(last[0] == b'\n')
}

/// Load records newest first, optionally only one job's, at most `limit`.
/// Reads from the end of the file, so small limits stay fast.
pub fn load_records(job_id: Option<&str>, limit: Option<usize>) -> Result<Vec<RunRecord>> {
    let limit = limit.unwrap_or(usize::MAX);
    let mut records = Vec::new();
    if limit == 0 {
        return Ok(records);
    }
    visit_newest_first(&paths::history_file()?, |record| {
        if job_id.is_none_or(|id| record.job_id == id) {
            records.push(record);
        }
        records.len() < limit
    })?;
    Ok(records)
}

/// Records that finished after `since`, newest first.
pub fn load_since(since: DateTime<Utc>) -> Result<Vec<RunRecord>> {
    let mut records = Vec::new();
    // Appended as they finish, so the first older one ends the search.
    visit_newest_first(&paths::history_file()?, |record| {
        let recent = record.finished_at >= since;
        if recent {
            records.push(record);
        }
        recent
    })?;
    Ok(records)
}

/// Find one run by its id.
pub fn find_record(job_id: &str, run_id: &str) -> Result<Option<RunRecord>> {
    let mut found = None;
    visit_newest_first(&paths::history_file()?, |record| {
        if record.run_id == run_id && record.job_id == job_id {
            found = Some(record);
        }
        found.is_none()
    })?;
    Ok(found)
}

/// Call `visit` for each valid record from the end of the file until it
/// returns false. Damaged lines are skipped.
fn visit_newest_first(path: &Path, mut visit: impl FnMut(RunRecord) -> bool) -> Result<()> {
    const CHUNK: usize = 64 * 1024;

    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            return Err(e).with_context(|| format!("failed to open {}", path.display()));
        }
    };
    let mut position = file.metadata()?.len();
    // The start of a line whose beginning lies in an earlier chunk.
    let mut carry: Vec<u8> = Vec::new();

    while position > 0 {
        let size = CHUNK.min(usize::try_from(position).unwrap_or(CHUNK));
        position -= size as u64;
        file.seek(SeekFrom::Start(position))?;
        let mut chunk = vec![0u8; size];
        file.read_exact(&mut chunk)?;
        chunk.append(&mut carry);

        let mut lines = chunk.split(|b| *b == b'\n');
        if position > 0 {
            carry = lines.next().unwrap_or_default().to_vec();
        }
        let complete: Vec<&[u8]> = lines.collect();
        for line in complete.into_iter().rev() {
            if let Ok(record) = serde_json::from_slice::<RunRecord>(line) {
                if !visit(record) {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

/// How far a reader of the growing file has come.
#[derive(Debug, Default)]
pub struct Position {
    /// Tells when compaction has replaced the file.
    file: Option<FileId>,
    offset: u64,
}

/// Append the records added since `position`. When the file was replaced,
/// start over.
pub fn read_new(position: &mut Position, records: &mut Vec<RunRecord>) -> Result<()> {
    let mut file = match File::open(paths::history_file()?) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            records.clear();
            *position = Position::default();
            return Ok(());
        }
        Err(e) => return Err(e).context("failed to open run history"),
    };
    let metadata = file.metadata()?;
    let file_id = Some(FileId::of(&metadata));
    if file_id != position.file || metadata.len() < position.offset {
        records.clear();
        *position = Position {
            file: file_id,
            offset: 0,
        };
    }

    file.seek(SeekFrom::Start(position.offset))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    // The last line may still be in the making.
    let complete = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    records.extend(
        bytes[..complete]
            .split(|b| *b == b'\n')
            .filter_map(|line| serde_json::from_slice(line).ok()),
    );
    position.offset += complete as u64;
    Ok(())
}

/// Tells files at the same path apart. The inode alone does not, since a new
/// file may get the number of a deleted one.
#[derive(Debug, PartialEq)]
struct FileId {
    inode: u64,
    created: Option<SystemTime>,
}

impl FileId {
    fn of(metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        let inode = std::os::unix::fs::MetadataExt::ino(metadata);
        #[cfg(not(unix))]
        let inode = 0;
        Self {
            inode,
            created: metadata.created().ok(),
        }
    }
}

/// Drop records older than `cutoff`. Rewrites the file only when needed.
pub fn compact(cutoff: DateTime<Utc>) -> Result<()> {
    let _lock = FileLock::history()?;
    let path = paths::history_file()?;
    if !path.exists() {
        return Ok(());
    }

    let mut kept: Vec<String> = Vec::new();
    let mut total = 0usize;
    for line in BufReader::new(File::open(&path)?).split(b'\n') {
        let line = line?;
        if line.is_empty() {
            continue;
        }
        total += 1;
        let recent = serde_json::from_slice::<RunRecord>(&line)
            .is_ok_and(|record| record.finished_at >= cutoff);
        if recent {
            kept.push(String::from_utf8_lossy(&line).into_owned());
        }
    }
    let excess = kept.len().saturating_sub(MAX_RECORDS);
    kept.drain(..excess);
    if kept.len() == total {
        return Ok(());
    }

    let mut data = kept.join("\n");
    if !data.is_empty() {
        data.push('\n');
    }
    atomic::atomic_write(&path, data.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::run_record::{RunStatus, Trigger};

    fn record(n: usize) -> RunRecord {
        let now = Utc::now();
        RunRecord {
            run_id: format!("r_{n}"),
            job_id: "job".to_string(),
            job_name: Some("پشتیبان ".repeat(20)),
            trigger: Trigger::Scheduled,
            scheduled_for: now,
            started_at: now,
            finished_at: now,
            status: RunStatus::Success,
            exit_code: Some(0),
            log_path: String::new(),
            failed_run_id: None,
            error_message: None,
            attempts: 1,
        }
    }

    #[test]
    fn reads_backwards_across_chunk_boundaries_and_skips_damage() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut text = String::new();
        for n in 0..1_000 {
            text.push_str(&serde_json::to_string(&record(n)).unwrap());
            text.push('\n');
            if n == 500 {
                text.push_str("{\"run_id\": \"torn\n");
            }
        }
        std::fs::write(&path, text).unwrap();

        let mut ids = Vec::new();
        visit_newest_first(&path, |r| {
            ids.push(r.run_id);
            true
        })
        .unwrap();
        let expected: Vec<String> = (0..1_000).rev().map(|n| format!("r_{n}")).collect();
        assert_eq!(ids, expected);
    }
}
