//! Proof of life: every scheduler tick leaves its time here.

use std::fs;

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use super::{atomic, paths};

/// The slowest healthy tick is one minute; allow two missed ones.
const STALE_AFTER_SECONDS: i64 = 180;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Heartbeat {
    pub last_tick_at: DateTime<Utc>,
    /// `systemd`, `launchd`, `daemon`, or `manual`.
    pub source: String,
    pub version: String,
    /// The PATH that jobs get when this scheduler starts them.
    pub path: String,
    #[serde(default)]
    pub last_maintenance_at: Option<DateTime<Utc>>,
}

impl Heartbeat {
    pub fn is_alive(&self, now: DateTime<Utc>) -> bool {
        // From the future means that the clock has been set back since.
        (now - self.last_tick_at).abs() < Duration::seconds(STALE_AFTER_SECONDS)
    }
}

pub fn load() -> Option<Heartbeat> {
    let data = fs::read_to_string(paths::heartbeat_file().ok()?).ok()?;
    serde_json::from_str(&data).ok()
}

pub fn save(heartbeat: &Heartbeat) -> Result<()> {
    atomic::atomic_write_json(&paths::heartbeat_file()?, heartbeat)
}
