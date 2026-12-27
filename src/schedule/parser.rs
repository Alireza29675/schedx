//! Turns what people type into a [`JobSchedule`].
//!
//! Accepted, case-insensitively:
//! - one-shot: `in 30m`, `5m`, `at 17:00`, `tomorrow at 9am`, an ISO timestamp
//!   (with an offset, or without one for local time)
//! - recurring: `every 90m`, `every day at 9am`, `weekdays at 9:30`,
//!   `every mon and thu at 18:00`, `hourly`, `@daily`
//! - standard 5-field cron

use std::collections::BTreeSet;

use anyhow::Result;
use chrono::{DateTime, Days, Duration, Local, NaiveDateTime, NaiveTime, TimeZone, Utc};

use crate::fail;
use crate::model::schedule::JobSchedule;
use crate::schedule::duration::{MAX_SECONDS, parse_seconds, unit_seconds};
use crate::schedule::occurrence::{next_after, parse_cron};

const EXAMPLES: &str = "Examples: 'every 30m', 'every day at 9am', 'weekdays at 18:30', \
                        'in 2h', 'tomorrow at 9am', '0 9 * * 1-5', '2030-03-01T14:00:00Z'";

pub fn parse_schedule(input: &str, now: DateTime<Utc>) -> Result<JobSchedule> {
    let text = input.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = text.to_lowercase();

    if text.is_empty() {
        fail!(Schedule, "Empty schedule.\n{EXAMPLES}");
    }

    if let Some(rest) = lower.strip_prefix("in ") {
        return parse_delay(input, rest, now);
    }
    if parse_seconds(&lower).is_some() {
        return parse_delay(input, &lower, now);
    }
    if let Some(schedule) = parse_nickname(&lower)? {
        return Ok(schedule);
    }
    if let Some(schedule) = parse_one_time_phrase(input, &lower, now)? {
        return Ok(schedule);
    }
    if let Some(rest) = lower.strip_prefix("every ") {
        if let Some(seconds) = parse_seconds(rest).or_else(|| unit_seconds(rest)) {
            return parse_interval(input, seconds);
        }
    }
    if let Some(schedule) = parse_calendar_phrase(&lower) {
        return Ok(schedule);
    }
    if text.split(' ').count() == 5 && looks_like_cron(&text) {
        return cron(&text);
    }
    if let Some(at) = parse_timestamp(&text) {
        return one_shot(input, at, now);
    }

    fail!(Schedule, "Could not parse schedule '{input}'.\n{EXAMPLES}")
}

fn parse_delay(input: &str, spec: &str, now: DateTime<Utc>) -> Result<JobSchedule> {
    match parse_seconds(spec) {
        None => fail!(
            Schedule,
            "Could not parse schedule '{input}'.\n\
             Write a delay such as 'in 30m', 'in 1h30m', or 'in 2 days'."
        ),
        Some(0) => fail!(
            Schedule,
            "Could not parse schedule '{input}': the delay must be greater than zero."
        ),
        Some(s) if s > MAX_SECONDS => fail!(
            Schedule,
            "Could not parse schedule '{input}': the delay is too long (maximum 10 years)."
        ),
        Some(s) => Ok(JobSchedule::OneShot {
            fire_at: now + Duration::seconds(i64::try_from(s)?),
        }),
    }
}

/// `every <duration>`: aligned to the clock when it divides evenly (every
/// 15m fires at :00, :15, :30, :45), otherwise a true fixed interval —
/// `*/45` in cron would fire at :00, :45, :00, which is not "every 45m".
fn parse_interval(input: &str, seconds: u64) -> Result<JobSchedule> {
    const HOUR: u64 = 3_600;
    const DAY: u64 = 86_400;

    if seconds == 0 {
        fail!(
            Schedule,
            "Could not parse schedule '{input}': the interval must be greater than zero."
        );
    }
    if seconds > MAX_SECONDS {
        fail!(
            Schedule,
            "Could not parse schedule '{input}': the interval is too long (maximum 10 years)."
        );
    }

    let expr = match seconds {
        60 => "* * * * *".to_string(),
        HOUR => "0 * * * *".to_string(),
        DAY => "0 0 * * *".to_string(),
        s if s % 60 == 0 && s < HOUR && HOUR % s == 0 => format!("*/{} * * * *", s / 60),
        s if s % HOUR == 0 && s < DAY && DAY % s == 0 => format!("0 */{} * * *", s / HOUR),
        s => return Ok(JobSchedule::RecurringInterval { every_seconds: s }),
    };
    Ok(JobSchedule::RecurringCron { expr })
}

fn parse_nickname(lower: &str) -> Result<Option<JobSchedule>> {
    let expr = match lower.trim_start_matches('@') {
        "hourly" => "0 * * * *",
        "daily" | "midnight" => "0 0 * * *",
        "weekly" => "0 0 * * 0",
        "monthly" | "every month" => "0 0 1 * *",
        "yearly" | "annually" | "every year" => "0 0 1 1 *",
        "reboot" => fail!(
            Schedule,
            "'@reboot' is not supported. Use your system's service manager for boot-time tasks."
        ),
        _ => return Ok(None),
    };
    Ok(Some(JobSchedule::RecurringCron {
        expr: expr.to_string(),
    }))
}

/// `at 17:00`, `today at 5pm`, `tomorrow at 9am`.
fn parse_one_time_phrase(
    input: &str,
    lower: &str,
    now: DateTime<Utc>,
) -> Result<Option<JobSchedule>> {
    let (day_offset, rolls_over, rest) = if let Some(rest) = lower.strip_prefix("tomorrow at ") {
        (1, false, rest)
    } else if let Some(rest) = lower.strip_prefix("today at ") {
        (0, false, rest)
    } else if let Some(rest) = lower.strip_prefix("at ") {
        (0, true, rest)
    } else {
        return Ok(None);
    };
    let Some(time) = parse_time(rest) else {
        fail!(
            Schedule,
            "Could not parse schedule '{input}': '{rest}' is not a time of day.\n\
             Write it like '9am', '9:30am', or '17:00'."
        );
    };

    let date = now.with_timezone(&Local).date_naive() + Days::new(day_offset);
    let mut at = resolve_local(date.and_time(time));
    if rolls_over && at.is_some_and(|t| t <= now) {
        at = resolve_local((date + Days::new(1)).and_time(time));
    }
    let Some(at) = at else {
        fail!(
            Schedule,
            "Could not parse schedule '{input}': that local time does not exist (clock change)."
        );
    };
    one_shot(input, at, now).map(Some)
}

/// `[every] <days> [at <time>[, <time>]]`.
fn parse_calendar_phrase(lower: &str) -> Option<JobSchedule> {
    let (days, times) = match lower.split_once(" at ") {
        Some((days, times)) => (days, times),
        // Without a time, only the explicit "every monday" form is clear.
        None if lower.starts_with("every ") => (lower, "00:00"),
        None => return None,
    };
    let days = days.strip_prefix("every ").unwrap_or(days);
    let dow = match days {
        "day" | "daily" => "*".to_string(),
        "weekday" | "weekdays" => "1-5".to_string(),
        "weekend" | "weekends" => "0,6".to_string(),
        list => {
            let numbers = split_list(list)
                .map(weekday_number)
                .collect::<Option<BTreeSet<u8>>>()?;
            join(&numbers)
        }
    };

    let times = split_list(times)
        .map(parse_time)
        .collect::<Option<Vec<_>>>()?;
    let minutes: BTreeSet<u32> = times.iter().map(chrono::Timelike::minute).collect();
    let hours: BTreeSet<u32> = times.iter().map(chrono::Timelike::hour).collect();
    if minutes.len() != 1 {
        // One cron line cannot express "9:00 and 17:30".
        return None;
    }
    Some(JobSchedule::RecurringCron {
        expr: format!("{} {} * * {dow}", join(&minutes), join(&hours)),
    })
}

fn split_list(list: &str) -> impl Iterator<Item = &str> {
    list.split(',')
        .flat_map(|part| part.split(" and "))
        .map(|part| part.trim().trim_start_matches("and ").trim())
        .filter(|part| !part.is_empty())
}

fn join<T: ToString>(items: &BTreeSet<T>) -> String {
    items
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn weekday_number(name: &str) -> Option<u8> {
    Some(match name.trim_end_matches('s') {
        "sun" | "sunday" => 0,
        "mon" | "monday" => 1,
        "tue" | "tuesday" => 2,
        "wed" | "wednesday" => 3,
        "thu" | "thur" | "thursday" => 4,
        "fri" | "friday" => 5,
        "sat" | "saturday" => 6,
        _ => return None,
    })
}

/// `9am`, `9:30 pm`, `17:00`, `noon`, `midnight`.
fn parse_time(text: &str) -> Option<NaiveTime> {
    match text.trim() {
        "noon" => return NaiveTime::from_hms_opt(12, 0, 0),
        "midnight" => return NaiveTime::from_hms_opt(0, 0, 0),
        _ => {}
    }
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let (clock, pm) = if let Some(clock) = compact.strip_suffix("am") {
        (clock, Some(false))
    } else if let Some(clock) = compact.strip_suffix("pm") {
        (clock, Some(true))
    } else {
        (compact.as_str(), None)
    };

    let (hour, minute) = match clock.split_once(':') {
        Some((h, m)) if m.len() == 2 => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        // A bare "9" could be morning or evening: require am/pm or minutes.
        None if pm.is_some() => (clock.parse::<u32>().ok()?, 0),
        _ => return None,
    };
    let hour = match pm {
        None => hour,
        Some(_) if !(1..=12).contains(&hour) => return None,
        Some(false) => hour % 12,
        Some(true) => hour % 12 + 12,
    };
    NaiveTime::from_hms_opt(hour, minute, 0)
}

fn looks_like_cron(text: &str) -> bool {
    text.chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit() || c == '*')
}

fn cron(expr: &str) -> Result<JobSchedule> {
    parse_cron(expr)?;
    let schedule = JobSchedule::RecurringCron {
        expr: expr.to_string(),
    };
    let now = Utc::now();
    if next_after(&schedule, now, now)?.is_none() {
        fail!(
            Schedule,
            "Cron expression '{expr}' never matches any date, so the job would never run."
        );
    }
    Ok(schedule)
}

fn parse_timestamp(text: &str) -> Option<DateTime<Utc>> {
    if let Ok(t) = DateTime::parse_from_rfc3339(text) {
        return Some(t.with_timezone(&Utc));
    }
    [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ]
    .iter()
    .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())
    .and_then(resolve_local)
}

fn resolve_local(naive: NaiveDateTime) -> Option<DateTime<Utc>> {
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.with_timezone(&Utc))
}

fn one_shot(input: &str, at: DateTime<Utc>, now: DateTime<Utc>) -> Result<JobSchedule> {
    if at <= now {
        fail!(
            Schedule,
            "Schedule '{input}' is in the past. Provide a future time."
        );
    }
    Ok(JobSchedule::OneShot { fire_at: at })
}

#[cfg(test)]
mod tests {
    use chrono::Timelike;

    use super::*;

    fn cron_of(input: &str) -> String {
        match parse_schedule(input, Utc::now()).unwrap() {
            JobSchedule::RecurringCron { expr } => expr,
            other => panic!("{input}: expected cron, got {other:?}"),
        }
    }

    fn interval_of(input: &str) -> u64 {
        match parse_schedule(input, Utc::now()).unwrap() {
            JobSchedule::RecurringInterval { every_seconds } => every_seconds,
            other => panic!("{input}: expected interval, got {other:?}"),
        }
    }

    fn fire_at(input: &str, now: DateTime<Utc>) -> DateTime<Utc> {
        match parse_schedule(input, now).unwrap() {
            JobSchedule::OneShot { fire_at } => fire_at,
            other => panic!("{input}: expected one-shot, got {other:?}"),
        }
    }

    #[test]
    fn even_intervals_align_to_the_clock() {
        for (input, expr) in [
            ("every minute", "* * * * *"),
            ("every 1m", "* * * * *"),
            ("every 5m", "*/5 * * * *"),
            ("Every 15 Minutes", "*/15 * * * *"),
            ("every 60m", "0 * * * *"),
            ("every hour", "0 * * * *"),
            ("every 2h", "0 */2 * * *"),
            ("every 24h", "0 0 * * *"),
            ("every 1d", "0 0 * * *"),
        ] {
            assert_eq!(cron_of(input), expr, "{input}");
        }
    }

    #[test]
    fn uneven_intervals_stay_even() {
        for (input, seconds) in [
            ("every 10s", 10),
            ("every 45m", 2_700),
            ("every 90m", 5_400),
            ("every 1h30m", 5_400),
            ("every 5h", 18_000),
            ("every 2d", 172_800),
            ("every week", 604_800),
        ] {
            assert_eq!(interval_of(input), seconds, "{input}");
        }
    }

    #[test]
    fn calendar_phrases() {
        for (input, expr) in [
            ("every day at 9am", "0 9 * * *"),
            ("daily at 17:30", "30 17 * * *"),
            ("weekdays at 9:30am", "30 9 * * 1-5"),
            ("every weekend at noon", "0 12 * * 0,6"),
            ("every monday at 14:00", "0 14 * * 1"),
            ("Mondays at 2 PM", "0 14 * * 1"),
            ("every mon, wed and fri at 8am", "0 8 * * 1,3,5"),
            ("every day at 9am and 5pm", "0 9,17 * * *"),
            ("every friday", "0 0 * * 5"),
            ("every day at 12am", "0 0 * * *"),
            ("@daily", "0 0 * * *"),
            ("hourly", "0 * * * *"),
            ("0 9 * * MON-FRI", "0 9 * * MON-FRI"),
        ] {
            assert_eq!(cron_of(input), expr, "{input}");
        }
    }

    #[test]
    fn one_time_phrases() {
        let now = Local
            .with_ymd_and_hms(2030, 5, 10, 12, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        let local = |t: DateTime<Utc>| t.with_timezone(&Local).format("%m-%d %H:%M").to_string();
        assert_eq!(fire_at("in 30m", now), now + Duration::minutes(30));
        assert_eq!(fire_at("1h30m", now), now + Duration::minutes(90));
        assert_eq!(local(fire_at("at 17:00", now)), "05-10 17:00");
        assert_eq!(local(fire_at("at 9am", now)), "05-11 09:00");
        assert_eq!(local(fire_at("tomorrow at 9am", now)), "05-11 09:00");
        assert_eq!(local(fire_at("2030-06-01 08:15", now)), "06-01 08:15");
        assert_eq!(fire_at("2030-06-01T08:00:00Z", now).hour(), 8);
    }

    #[test]
    fn rejects_what_it_cannot_honour() {
        for input in [
            "",
            "garbage",
            "every 0s",
            "in 0m",
            "in 4000000000d",
            "every 99999999999d",
            "99 9 * * *",
            "0 0 31 2 *",
            "0 9 * *",
            "every day at 9",
            "every day at 25:00",
            "every day at 9am and 5:30pm",
            "at 13pm",
            "2020-01-01T00:00:00Z",
            "@reboot",
        ] {
            assert!(
                parse_schedule(input, Utc::now()).is_err(),
                "{input:?} should be rejected"
            );
        }
    }
}
