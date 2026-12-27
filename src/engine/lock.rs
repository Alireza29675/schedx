use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use fs4::fs_std::FileExt;

use crate::store::paths;

/// An RAII lock guard backed by an OS advisory file lock.
/// The lock is released when dropped (or when the process exits).
pub struct FileLock {
    _file: File,
}

impl FileLock {
    /// Guards `jobs.json` (blocking).
    pub fn state() -> Result<Self> {
        Self::acquire(&paths::state_lock_path()?)
    }

    /// Guards appends to and compaction of the run history (blocking).
    pub fn history() -> Result<Self> {
        Self::acquire(&paths::history_lock_path()?)
    }

    /// One scheduler tick at a time. `None` if another one is in progress.
    pub fn try_dispatch() -> Result<Option<Self>> {
        Self::try_acquire(&paths::dispatch_lock_path()?)
    }

    /// One daemon per `SCHEDX_HOME`. `None` if one is already running.
    pub fn try_daemon() -> Result<Option<Self>> {
        Self::try_acquire(&paths::locks_dir()?.join("daemon.lock"))
    }

    /// One run per job. `None` if the job is running.
    pub fn try_job(job_id: &str) -> Result<Option<Self>> {
        Self::try_acquire(&paths::job_lock_path(job_id)?)
    }

    /// Like [`FileLock::try_job`], but rides out the brief moments in which
    /// another process merely checks whether the job is running.
    pub fn job_within(job_id: &str, patience: Duration) -> Result<Option<Self>> {
        let deadline = Instant::now() + patience;
        loop {
            if let Some(lock) = Self::try_job(job_id)? {
                return Ok(Some(lock));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Is a run of this job in progress? Uses a shared lock, so concurrent
    /// checks do not see each other.
    pub fn is_job_locked(job_id: &str) -> bool {
        let Ok(path) = paths::job_lock_path(job_id) else {
            return false;
        };
        let Ok(file) = File::open(path) else {
            return false;
        };
        FileExt::try_lock_shared(&file).is_err_and(|e| is_contended(&e))
    }

    /// Take the first free one of `count` numbered slots.
    pub fn try_slot(prefix: &str, count: u32) -> Result<Option<Self>> {
        let dir = paths::locks_dir()?;
        for n in 0..count {
            if let Some(lock) = Self::try_acquire(&dir.join(format!("{prefix}-{n}.lock")))? {
                return Ok(Some(lock));
            }
        }
        Ok(None)
    }

    fn acquire(path: &Path) -> Result<Self> {
        let file = open(path)?;
        file.lock_exclusive()
            .with_context(|| format!("failed to acquire lock: {}", path.display()))?;
        Ok(Self { _file: file })
    }

    fn try_acquire(path: &Path) -> Result<Option<Self>> {
        let file = open(path)?;
        match file.try_lock_exclusive() {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(e) if is_contended(&e) => Ok(None),
            Err(e) => Err(e).with_context(|| format!("failed to acquire lock: {}", path.display())),
        }
    }
}

fn is_contended(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::WouldBlock
        || e.raw_os_error() == fs4::lock_contended_error().raw_os_error()
}

fn open(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)
        .with_context(|| format!("failed to open lock file: {}", path.display()))
}
