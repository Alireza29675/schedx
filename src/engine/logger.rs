//! Per-run log files, plus the small rotating logs schedx keeps for itself.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

use crate::fail;
use crate::store::paths;

/// Size at which schedx's own logs roll over to `<name>.1`.
const ROTATE_AT: u64 = 1024 * 1024;

/// The log of a run in progress. The child process writes to it directly;
/// this side adds schedx's own lines, echoes output, and caps the size.
pub struct RunLog {
    file: File,
    path: PathBuf,
    pub relative_path: String,
    max_bytes: u64,
    /// Position up to which output was echoed; `None` when not echoing.
    echoed: Option<u64>,
}

impl RunLog {
    pub fn create(job_id: &str, run_id: &str, max_bytes: u64, echo: bool) -> Result<Self> {
        let path = run_log_path(job_id, run_id)?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // Append mode, so writes land at the end even after `trim` shortens
        // the file underneath a running child.
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("failed to create log file: {}", path.display()))?;
        paths::set_file_permissions(&path)?;
        Ok(Self {
            file,
            path,
            relative_path: format!("logs/{job_id}/{run_id}.log"),
            max_bytes,
            echoed: echo.then_some(0),
        })
    }

    /// A handle for the child process to write to.
    pub fn handle(&self) -> Result<File> {
        Ok(self.file.try_clone()?)
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.file.write_all(bytes).ok();
    }

    /// Add a line from schedx itself, set apart from the job's own output.
    pub fn note(&mut self, message: &str) {
        self.write(format!("[schedx] {message}\n").as_bytes());
    }

    /// Echo new output and cut the log back when it has outgrown its limit.
    /// Called regularly while the job runs.
    pub fn pump(&mut self) {
        self.echo();
        // Let it overshoot, so a chatty job is not rewritten on every call.
        if self.max_bytes > 0 && self.len() > self.max_bytes * 2 {
            self.trim().ok();
        }
    }

    /// Final echo and size cap once the job is done.
    pub fn finish(&mut self) {
        self.echo();
        if self.max_bytes > 0 && self.len() > self.max_bytes {
            self.trim().ok();
        }
    }

    fn len(&self) -> u64 {
        self.file.metadata().map_or(0, |m| m.len())
    }

    fn echo(&mut self) {
        let Some(from) = self.echoed else { return };
        if let Ok((bytes, end)) = read_from(&self.path, from, u64::MAX) {
            let mut out = std::io::stdout().lock();
            out.write_all(&bytes).and_then(|()| out.flush()).ok();
            self.echoed = Some(end);
        }
    }

    /// Keep the last `max_bytes`: failures explain themselves at the end.
    fn trim(&mut self) -> Result<()> {
        let start = self.len().saturating_sub(self.max_bytes);
        let (tail, _) = read_from(&self.path, start, u64::MAX)?;
        self.file.set_len(0)?;
        self.note(&format!(
            "earlier output dropped: the log reached its limit of {} MB (config max_log_mb)",
            self.max_bytes / (1024 * 1024)
        ));
        self.write(&tail);
        if self.echoed.is_some() {
            self.echoed = Some(self.len());
        }
        Ok(())
    }
}

/// Path of a run's log. Ids come from users and URLs, so anything that could
/// escape the log directory is refused.
pub fn run_log_path(job_id: &str, run_id: &str) -> Result<PathBuf> {
    for id in [job_id, run_id] {
        let safe = !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !safe {
            fail!(Usage, "'{id}' is not a valid id");
        }
    }
    Ok(paths::job_log_dir(job_id)?.join(format!("{run_id}.log")))
}

/// Read up to `limit` bytes from `offset`; returns them with the position
/// after the last one. Starts over when the file has become shorter.
pub fn read_from(path: &Path, offset: u64, limit: u64) -> std::io::Result<(Vec<u8>, u64)> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let start = if offset > len { 0 } else { offset };
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    let end = start + bytes.len() as u64;
    Ok((bytes, end))
}

/// The whole log, or its last `lines`, as text. Undecodable bytes are
/// replaced rather than refused.
pub fn read_text(path: &Path, lines: Option<usize>) -> Result<String> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let Some(count) = lines else {
        return Ok(text.into_owned());
    };
    let all: Vec<&str> = text.lines().collect();
    let mut tail = all[all.len().saturating_sub(count)..].join("\n");
    if !tail.is_empty() {
        tail.push('\n');
    }
    Ok(tail)
}

/// Open one of schedx's own logs for appending, rolling it over when full.
pub fn open_rotating(path: &Path) -> Result<File> {
    if fs::metadata(path).is_ok_and(|m| m.len() > ROTATE_AT) {
        let mut old = path.as_os_str().to_owned();
        old.push(".1");
        fs::rename(path, old).ok();
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    paths::set_file_permissions(path)?;
    Ok(file)
}

/// Delete run logs last written before `cutoff`, and emptied directories.
pub fn cleanup_old_logs(cutoff: DateTime<Utc>) -> Result<()> {
    let logs_dir = paths::logs_dir()?;
    if !logs_dir.exists() {
        return Ok(());
    }
    for job_dir in fs::read_dir(&logs_dir)?.filter_map(Result::ok) {
        let Ok(entries) = fs::read_dir(job_dir.path()) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let expired = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|modified| DateTime::<Utc>::from(modified) < cutoff);
            if expired {
                fs::remove_file(entry.path()).ok();
            }
        }
        // Only succeeds when nothing is left inside.
        fs::remove_dir(job_dir.path()).ok();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_ids_cannot_escape_the_log_directory() {
        assert!(run_log_path("abc123", "r_20260101000000_ab12cd").is_ok());
        for bad in ["", "..", "../x", "a/b", "/etc/passwd", "a.b", "a\\b"] {
            assert!(run_log_path("abc123", bad).is_err(), "{bad}");
            assert!(run_log_path(bad, "r_1").is_err(), "{bad}");
        }
    }

    #[test]
    fn trimming_keeps_the_end_of_the_output() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.log");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)
            .unwrap();
        let mut log = RunLog {
            file,
            path: path.clone(),
            relative_path: String::new(),
            max_bytes: 100,
            echoed: None,
        };
        let mut child = log.handle().unwrap();
        for n in 0..50 {
            writeln!(child, "line {n}").unwrap();
            log.pump();
        }
        writeln!(child, "the end").unwrap();
        log.finish();

        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("[schedx] earlier output dropped"),
            "{text}"
        );
        assert!(text.ends_with("line 49\nthe end\n"), "{text}");
        assert!(text.len() < 250, "{}", text.len());
    }
}
