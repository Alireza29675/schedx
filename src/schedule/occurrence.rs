//! When does a schedule fire? The single source of truth used by the
//! dispatcher, the CLI, and the dashboard.

use anyhow::Result;
use chrono::{DateTime, Duration, Local, TimeZone, Utc};
use croner::Cron;
use croner::errors::CronError;
use croner::parser::{CronParser, FixedTimeRule, Seconds, Year};

use crate::fail;
use crate::model::job::{Job, JobStatus};
use crate::model::schedule::JobSchedule;

/// Parse a standard 5-field cron expression (0 and 7 are Sunday; restricting
/// both day fields means "either", as in every Unix cron).
pub fn parse_cron(expr: &str) -> Result<Cron> {
    let parsed = CronParser::builder()
        .seconds(Seconds::Disallowed)
        .year(Year::Disallowed)
        .sloppy_ranges(true)
        .fixed_time_rule(FixedTimeRule::NoWildcard)
        .build()
        .parse(&shorten_names(expr));
    match parsed {
        Ok(cron) => Ok(cron),
        Err(e) => fail!(
            Schedule,
            "Invalid cron expression '{expr}': {e}\n\
             Fields are: minute hour day-of-month month day-of-week. Example: '0 9 * * 1-5'"
        ),
    }
}

/// `Monday` and `january` as `Mon` and `jan`: cron knows short names only, but
/// jobs from older versions may have the full ones.
fn shorten_names(expr: &str) -> String {
    const NAMES: &[&str] = &[
        "sunday",
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "january",
        "february",
        "march",
        "april",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    expr.split_inclusive(|c: char| !c.is_ascii_alphabetic())
        .map(|piece| {
            let word = piece.trim_end_matches(|c: char| !c.is_ascii_alphabetic());
            if NAMES.contains(&word.to_ascii_lowercase().as_str()) {
                format!("{}{}", &word[..3], &piece[word.len()..])
            } else {
                piece.to_string()
            }
        })
        .collect()
}

/// First occurrence strictly after `after`. `anchor` fixes the phase of
/// interval schedules.
pub fn next_after(
    schedule: &JobSchedule,
    anchor: DateTime<Utc>,
    after: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>> {
    match schedule {
        JobSchedule::RecurringCron { expr } => cron_next(&parse_cron(expr)?, after, &Local),
        JobSchedule::RecurringInterval { every_seconds } => {
            let step = interval_step(*every_seconds);
            let elapsed = (after - anchor).num_milliseconds();
            let periods = if elapsed < 0 {
                1
            } else {
                elapsed / (step * 1000) + 1
            };
            Ok(offset(anchor, periods, step))
        }
        JobSchedule::OneShot { fire_at } => Ok((*fire_at > after).then_some(*fire_at)),
    }
}

/// Latest occurrence in `(anchor, now]` — the one catch-up run after
/// downtime, however many ticks were missed.
pub fn latest_due(
    schedule: &JobSchedule,
    anchor: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>> {
    match schedule {
        JobSchedule::RecurringCron { expr } => {
            cron_latest_due(&parse_cron(expr)?, anchor, now, &Local)
        }
        JobSchedule::RecurringInterval { every_seconds } => {
            let step = interval_step(*every_seconds);
            let periods = (now - anchor).num_seconds() / step;
            Ok(if periods < 1 {
                None
            } else {
                offset(anchor, periods, step)
            })
        }
        JobSchedule::OneShot { fire_at } => Ok((*fire_at <= now).then_some(*fire_at)),
    }
}

fn cron_next<Tz: TimeZone>(
    cron: &Cron,
    after: DateTime<Utc>,
    tz: &Tz,
) -> Result<Option<DateTime<Utc>>> {
    match cron.find_next_occurrence(&after.with_timezone(tz), false) {
        Ok(t) => Ok(Some(t.with_timezone(&Utc))),
        Err(CronError::TimeSearchLimitExceeded) => Ok(None),
        Err(e) => fail!(Schedule, "Could not evaluate cron expression: {e}"),
    }
}

fn cron_latest_due<Tz: TimeZone>(
    cron: &Cron,
    anchor: DateTime<Utc>,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Result<Option<DateTime<Utc>>> {
    let previous = match cron.find_previous_occurrence(&now.with_timezone(tz), true) {
        Ok(t) => t.with_timezone(&Utc),
        Err(CronError::TimeSearchLimitExceeded) => return Ok(None),
        Err(e) => fail!(Schedule, "Could not evaluate cron expression: {e}"),
    };
    // Looking back misses the hour that repeats when summer time ends;
    // looking forward does not. Usually the first step is past `now`.
    let mut latest = previous.max(anchor);
    while let Some(next) = cron_next(cron, latest, tz)?.filter(|next| *next <= now) {
        latest = next;
    }
    Ok((latest > anchor).then_some(latest))
}

fn interval_step(every_seconds: u64) -> i64 {
    i64::try_from(every_seconds)
        .unwrap_or(i64::MAX / 1000)
        .clamp(1, i64::MAX / 1000)
}

fn offset(anchor: DateTime<Utc>, periods: i64, step: i64) -> Option<DateTime<Utc>> {
    let delta = Duration::try_seconds(periods.checked_mul(step)?)?;
    anchor.checked_add_signed(delta)
}

/// The next `count` occurrences after `after`.
pub fn upcoming(
    schedule: &JobSchedule,
    anchor: DateTime<Utc>,
    after: DateTime<Utc>,
    count: usize,
) -> Vec<DateTime<Utc>> {
    let mut out = Vec::with_capacity(count);
    let mut cursor = after;
    while out.len() < count {
        match next_after(schedule, anchor, cursor) {
            Ok(Some(t)) => {
                out.push(t);
                cursor = t;
            }
            _ => break,
        }
    }
    out
}

/// How far the clock may jump back before jobs are counted anew.
const CLOCK_TOLERANCE: Duration = Duration::minutes(1);

impl Job {
    /// If the clock was wrongly ahead for a while, the job has been scheduled
    /// in what is now the future, and would wait until then. Count from now
    /// instead. Returns whether that was necessary.
    pub fn recount_if_ahead(&mut self, now: DateTime<Utc>) -> bool {
        let ahead = !self.is_one_shot() && self.anchor() > now + CLOCK_TOLERANCE;
        if ahead {
            self.last_scheduled_at = Some(now);
        }
        ahead
    }

    /// The time from which the next occurrence is counted.
    pub fn anchor(&self) -> DateTime<Utc> {
        self.last_scheduled_at.unwrap_or(self.created_at)
    }

    /// The occurrence this job owes right now, if any. Ignores status,
    /// skips, and in-flight claims.
    pub fn due_at(&self, now: DateTime<Utc>) -> Result<Option<DateTime<Utc>>> {
        if let JobSchedule::OneShot { fire_at } = &self.schedule {
            // Already handled when something was scheduled at or after it.
            if self.last_scheduled_at.is_some_and(|last| last >= *fire_at) {
                return Ok(None);
            }
        }
        latest_due(&self.schedule, self.anchor(), now)
    }

    /// When the job will actually run next, honouring skips and a run that
    /// is already claimed. Returns a past time when a run is due but the
    /// scheduler has not picked it up yet. `None` unless active.
    pub fn next_run(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        if self.status != JobStatus::Active {
            return None;
        }
        self.next_run_ignoring_status(now)
    }

    /// Like [`Job::next_run`], for "would run at" display on paused jobs.
    pub fn next_run_ignoring_status(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        if let JobSchedule::OneShot { fire_at } = &self.schedule {
            let handled = self.last_scheduled_at.is_some_and(|last| last >= *fire_at);
            return (!handled && self.in_flight.is_none()).then_some(*fire_at);
        }

        let mut skips = self.skip_remaining;
        let paused = self.status == JobStatus::Paused;
        if self.in_flight.is_none() && !paused {
            if let Some(due) = self.due_at(now).ok().flatten() {
                if skips == 0 {
                    return Some(due);
                }
                skips -= 1;
            }
        }

        // Resuming re-anchors at that moment, so a paused interval would
        // count from now.
        let mut anchor = if paused { now } else { self.anchor() };
        if let Some(claim) = &self.in_flight {
            anchor = anchor.max(claim.scheduled_for);
        }
        let mut next = next_after(&self.schedule, anchor, now).ok().flatten()?;
        for _ in 0..skips {
            next = next_after(&self.schedule, anchor, next).ok().flatten()?;
        }
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Datelike, NaiveDate, Timelike, Weekday};

    use super::*;

    fn cron(expr: &str) -> JobSchedule {
        JobSchedule::RecurringCron {
            expr: expr.to_string(),
        }
    }

    fn local(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        Local
            .with_ymd_and_hms(y, m, d, h, min, 0)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn weekday_range_is_monday_to_friday() {
        // The library schedx used before counted Sunday as 1, which moved
        // every numeric weekday one day early.
        let start = local(2026, 3, 1, 0, 0); // a Sunday
        let days: Vec<Weekday> = upcoming(&cron("0 9 * * 1-5"), start, start, 6)
            .iter()
            .map(|t| t.with_timezone(&Local).weekday())
            .collect();
        assert_eq!(
            days,
            [
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
                Weekday::Fri,
                Weekday::Mon
            ]
        );
    }

    #[test]
    fn zero_and_seven_are_both_sunday() {
        let start = local(2026, 3, 2, 0, 0);
        for expr in ["0 9 * * 0", "0 9 * * 7", "0 9 * * SUN"] {
            let next = upcoming(&cron(expr), start, start, 1)[0].with_timezone(&Local);
            assert_eq!(next.weekday(), Weekday::Sun, "{expr}");
        }
    }

    #[test]
    fn day_of_month_or_day_of_week_when_both_restricted() {
        let start = local(2026, 3, 2, 12, 0); // Monday the 2nd, after 09:00
        let times = upcoming(&cron("0 9 13 * 5"), start, start, 3);
        let days: Vec<u32> = times
            .iter()
            .map(|t| t.with_timezone(&Local).day())
            .collect();
        assert_eq!(days, [6, 13, 20]);
    }

    #[test]
    fn latest_due_matches_the_last_forward_occurrence() {
        let anchor = local(2026, 3, 1, 0, 0);
        let now = local(2026, 3, 9, 10, 7);
        for expr in ["*/5 * * * *", "0 9 * * 1-5", "30 2 * * *", "0 0 1 * *"] {
            let schedule = cron(expr);
            let mut expected = None;
            let mut cursor = anchor;
            while let Some(t) = next_after(&schedule, anchor, cursor).unwrap() {
                if t > now {
                    break;
                }
                expected = Some(t);
                cursor = t;
            }
            assert_eq!(
                latest_due(&schedule, anchor, now).unwrap(),
                expected,
                "{expr}"
            );
        }
    }

    #[test]
    fn latest_due_is_fast_after_years_of_downtime() {
        let started = std::time::Instant::now();
        let due = latest_due(
            &cron("* * * * *"),
            local(2006, 1, 1, 0, 0),
            local(2026, 1, 1, 0, 0),
        )
        .unwrap();
        assert_eq!(due, Some(local(2026, 1, 1, 0, 0)));
        assert!(started.elapsed().as_millis() < 500);
    }

    /// Europe/Berlin around its 2026 clock changes, as a minimal time zone.
    #[derive(Clone, Copy, Debug)]
    struct Berlin;

    impl Berlin {
        fn offset_at_utc(utc: chrono::NaiveDateTime) -> chrono::FixedOffset {
            let day = |m, d| {
                NaiveDate::from_ymd_opt(2026, m, d)
                    .unwrap()
                    .and_hms_opt(1, 0, 0)
                    .unwrap()
            };
            let summer = utc >= day(3, 29) && utc < day(10, 25);
            chrono::FixedOffset::east_opt(if summer { 7_200 } else { 3_600 }).unwrap()
        }
    }

    impl TimeZone for Berlin {
        type Offset = chrono::FixedOffset;
        fn from_offset(_: &Self::Offset) -> Self {
            Self
        }
        fn offset_from_local_date(&self, _: &NaiveDate) -> chrono::MappedLocalTime<Self::Offset> {
            unimplemented!()
        }
        fn offset_from_local_datetime(
            &self,
            local: &chrono::NaiveDateTime,
        ) -> chrono::MappedLocalTime<Self::Offset> {
            let valid: Vec<_> = [7_200, 3_600]
                .into_iter()
                .filter_map(chrono::FixedOffset::east_opt)
                .filter(|o| Self::offset_at_utc(*local - *o) == *o)
                .collect();
            match valid.as_slice() {
                [] => chrono::MappedLocalTime::None,
                [one] => chrono::MappedLocalTime::Single(*one),
                [first, second, ..] => chrono::MappedLocalTime::Ambiguous(*first, *second),
            }
        }
        fn offset_from_utc_date(&self, _: &NaiveDate) -> Self::Offset {
            unimplemented!()
        }
        fn offset_from_utc_datetime(&self, utc: &chrono::NaiveDateTime) -> Self::Offset {
            Self::offset_at_utc(*utc)
        }
    }

    #[test]
    fn daily_job_runs_exactly_once_on_dst_days() {
        let daily = parse_cron("30 2 * * *").unwrap();
        for (month, day) in [(3, 28), (10, 24)] {
            let start = Berlin
                .with_ymd_and_hms(2026, month, day, 12, 0, 0)
                .unwrap()
                .with_timezone(&Utc);
            let first = cron_next(&daily, start, &Berlin).unwrap().unwrap();
            let second = cron_next(&daily, first, &Berlin).unwrap().unwrap();
            let days = [first, second].map(|t| t.with_timezone(&Berlin).day());
            assert_eq!(days, [day + 1, day + 2], "month {month}");
            // The dispatcher looks backwards; it must agree.
            let noon = first + Duration::hours(9);
            assert_eq!(
                cron_latest_due(&daily, start, noon, &Berlin).unwrap(),
                Some(first)
            );
            assert_eq!(
                cron_latest_due(&daily, first, noon, &Berlin).unwrap(),
                None,
                "must not fire twice in month {month}"
            );
        }
    }

    #[test]
    fn looking_back_agrees_with_looking_forward_on_dst_days() {
        for expr in [
            "* * * * *",
            "*/15 * * * *",
            "0 * * * *",
            "30 2 * * *",
            "0 2,3 * * *",
        ] {
            let cron = parse_cron(expr).unwrap();
            for (month, day) in [(3, 28), (10, 24)] {
                let start = Berlin
                    .with_ymd_and_hms(2026, month, day, 22, 0, 0)
                    .unwrap()
                    .with_timezone(&Utc);
                // Tick every five minutes, as the dispatcher would.
                let (mut anchor, mut forward) = (start, start);
                for minutes in (5..=600).step_by(5) {
                    let now = start + Duration::minutes(minutes);
                    let mut expected = None;
                    while let Some(t) = cron_next(&cron, forward, &Berlin)
                        .unwrap()
                        .filter(|t| *t <= now)
                    {
                        forward = t;
                        expected = Some(t);
                    }
                    let due = cron_latest_due(&cron, anchor, now, &Berlin).unwrap();
                    assert_eq!(due, expected, "{expr} in month {month} at {now}");
                    anchor = due.unwrap_or(anchor);
                }
            }
        }
    }

    #[test]
    fn full_names_of_days_and_months_are_understood() {
        let start = local(2026, 3, 4, 12, 0); // a Wednesday
        for (long, short) in [
            ("0 9 * * Monday-friday", "0 9 * * 1-5"),
            ("0 9 1 January,JULY *", "0 9 1 1,7 *"),
        ] {
            let times = |expr| upcoming(&cron(expr), start, start, 8);
            assert_eq!(times(long), times(short));
        }
    }

    #[test]
    fn intervals_keep_their_phase() {
        let anchor = local(2026, 3, 1, 10, 0);
        let every = JobSchedule::RecurringInterval {
            every_seconds: 5_400,
        };
        let now = local(2026, 3, 1, 13, 10);
        assert_eq!(
            latest_due(&every, anchor, now).unwrap(),
            Some(local(2026, 3, 1, 13, 0))
        );
        assert_eq!(
            next_after(&every, anchor, now).unwrap(),
            Some(local(2026, 3, 1, 14, 30))
        );
        assert_eq!(
            next_after(&every, anchor, anchor)
                .unwrap()
                .unwrap()
                .minute(),
            30
        );
    }

    #[test]
    fn impossible_dates_never_fire() {
        let start = local(2026, 3, 1, 0, 0);
        assert_eq!(next_after(&cron("0 0 31 2 *"), start, start).unwrap(), None);
    }
}
