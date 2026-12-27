use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Parsed schedule representation stored in job state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobSchedule {
    /// Standard 5-field cron, evaluated in the machine's local time zone.
    RecurringCron {
        expr: String,
    },
    /// Fixed interval, counted from the last scheduled time.
    RecurringInterval {
        every_seconds: u64,
    },
    OneShot {
        fire_at: DateTime<Utc>,
    },
}

impl JobSchedule {
    pub fn is_one_shot(&self) -> bool {
        matches!(self, Self::OneShot { .. })
    }
}
