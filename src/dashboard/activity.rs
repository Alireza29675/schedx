//! Numbers for charts, computed from the run history.

use std::collections::HashMap;

use chrono::{DateTime, Days, Duration, Local, NaiveDate, NaiveTime, TimeZone, Timelike, Utc};
use serde::Serialize;

use crate::model::run_record::{RunRecord, RunStatus, Trigger};
use crate::ops::overview::RunCounts;

/// How many runs the small bars next to a job show.
const RECENT_RUNS: usize = 20;

/// The time span of the activity chart.
#[derive(Debug, Clone, Copy)]
pub enum Range {
    Day,
    Week,
    Month,
}

impl Range {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "24h" => Some(Self::Day),
            "7d" => Some(Self::Week),
            "30d" => Some(Self::Month),
            _ => None,
        }
    }

    /// Start times of the bars, oldest first: whole hours or local days.
    fn starts(self, now: DateTime<Utc>) -> Vec<DateTime<Utc>> {
        let days = match self {
            Self::Day => {
                let seconds = i64::from(now.minute() * 60 + now.second());
                let hour = now - Duration::seconds(seconds) - nanoseconds_of(now);
                return (0..24).rev().map(|n| hour - Duration::hours(n)).collect();
            }
            Self::Week => 7,
            Self::Month => 30,
        };
        let today = now.with_timezone(&Local).date_naive();
        (0..days)
            .rev()
            .filter_map(|n| {
                let midnight = (today - Days::new(n)).and_time(NaiveTime::MIN);
                Local.from_local_datetime(&midnight).earliest()
            })
            .map(|start| start.to_utc())
            .collect()
    }

    fn date_of(self, start: DateTime<Utc>) -> Option<NaiveDate> {
        match self {
            Self::Day => None,
            Self::Week | Self::Month => Some(start.with_timezone(&Local).date_naive()),
        }
    }
}

fn nanoseconds_of(time: DateTime<Utc>) -> Duration {
    Duration::nanoseconds(i64::from(time.nanosecond()))
}

#[derive(Debug, Serialize)]
pub struct Bucket {
    pub start: DateTime<Utc>,
    /// For a whole day: which one it is where the scheduler runs. The browser
    /// may be in another time zone.
    pub date: Option<NaiveDate>,
    #[serde(flatten)]
    pub counts: RunCounts,
}

/// Runs per hour or day. `records` are oldest first.
pub fn activity(records: &[RunRecord], range: Range, now: DateTime<Utc>) -> Vec<Bucket> {
    let starts = range.starts(now);
    let position = |time| records.partition_point(|record| record.finished_at < time);
    starts
        .iter()
        .enumerate()
        .map(|(i, start)| {
            let from = position(*start);
            let to = starts
                .get(i + 1)
                .map_or(records.len(), |end| position(*end));
            Bucket {
                start: *start,
                date: range.date_of(*start),
                counts: RunCounts::of(&records[from..to.max(from)]),
            }
        })
        .collect()
}

/// A run as one small bar.
#[derive(Debug, Serialize)]
pub struct RecentRun {
    pub run_id: String,
    pub status: RunStatus,
    pub finished_at: DateTime<Utc>,
    pub duration_ms: i64,
}

/// The latest runs of every job, oldest first.
pub fn recent_runs(records: &[RunRecord]) -> HashMap<String, Vec<RecentRun>> {
    let mut by_job: HashMap<String, Vec<RecentRun>> = HashMap::new();
    for record in records.iter().rev() {
        if record.trigger == Trigger::Fallback {
            continue;
        }
        let runs = by_job.entry(record.job_id.clone()).or_default();
        if runs.len() < RECENT_RUNS {
            runs.push(RecentRun {
                run_id: record.run_id.clone(),
                status: record.status,
                finished_at: record.finished_at,
                duration_ms: record.duration_ms(),
            });
        }
    }
    for runs in by_job.values_mut() {
        runs.reverse();
    }
    by_job
}

#[derive(Debug, Serialize)]
pub struct JobStats {
    #[serde(flatten)]
    pub counts: RunCounts,
    /// Of the successful runs.
    pub median_duration_ms: Option<i64>,
}

/// Statistics over one job's runs in the kept history.
pub fn job_stats(records: &[RunRecord], job_id: &str) -> JobStats {
    let own = || records.iter().filter(|record| record.job_id == job_id);
    let mut durations: Vec<i64> = own()
        .filter(|r| r.status == RunStatus::Success && r.trigger != Trigger::Fallback)
        .map(RunRecord::duration_ms)
        .collect();
    durations.sort_unstable();
    JobStats {
        counts: RunCounts::of(own()),
        median_duration_ms: durations.get(durations.len() / 2).copied(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(minutes_ago: i64, status: RunStatus, now: DateTime<Utc>) -> RunRecord {
        let finished_at = now - Duration::minutes(minutes_ago);
        RunRecord {
            run_id: format!("r_{minutes_ago}"),
            job_id: "job".to_string(),
            job_name: None,
            trigger: Trigger::Scheduled,
            scheduled_for: finished_at,
            started_at: finished_at - Duration::seconds(minutes_ago),
            finished_at,
            status,
            exit_code: None,
            log_path: String::new(),
            failed_run_id: None,
            error_message: None,
            attempts: 1,
        }
    }

    #[test]
    fn counts_every_recent_run_exactly_once() {
        let now = "2026-03-10T12:30:15.5Z".parse().unwrap();
        let records = [
            record(3 * 24 * 60, RunStatus::Success, now),
            record(100, RunStatus::Failed, now),
            record(45, RunStatus::Success, now),
            record(5, RunStatus::SkippedOverlap, now),
            record(1, RunStatus::Success, now),
        ];

        let day = activity(&records, Range::Day, now);
        assert_eq!(day.len(), 24);
        assert_eq!(
            day[23].start,
            "2026-03-10T12:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        assert_eq!((day[23].counts.finished, day[23].counts.skipped), (1, 1));
        assert_eq!(day[22].counts.succeeded, 1);
        assert_eq!(day[21].counts.failed + day[22].counts.failed, 1);

        for (range, length) in [(Range::Week, 7), (Range::Month, 30)] {
            let days = activity(&records, range, now);
            assert_eq!(days.len(), length);
            assert_eq!(days.iter().map(|d| d.counts.finished).sum::<usize>(), 4);
        }
    }

    #[test]
    fn stats_ignore_failed_runs_for_durations() {
        let now = Utc::now();
        let records = [
            record(9, RunStatus::Failed, now),
            record(7, RunStatus::Success, now),
            record(5, RunStatus::Success, now),
            record(3, RunStatus::Success, now),
        ];
        let stats = job_stats(&records, "job");
        assert_eq!(stats.median_duration_ms, Some(5_000));
        assert_eq!(stats.counts.finished, 4);
        assert_eq!(job_stats(&records, "other").median_duration_ms, None);
    }
}
