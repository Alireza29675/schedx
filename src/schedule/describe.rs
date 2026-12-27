//! Plain-English schedule descriptions, so people can confirm that schedx
//! understood what they meant.

use chrono::Local;

use crate::model::schedule::JobSchedule;
use crate::schedule::duration::format_seconds;
use crate::schedule::occurrence::parse_cron;

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

pub fn describe(schedule: &JobSchedule) -> String {
    match schedule {
        JobSchedule::RecurringCron { expr } => describe_cron(expr),
        JobSchedule::RecurringInterval { every_seconds } => {
            format!("Every {}", format_seconds(*every_seconds))
        }
        JobSchedule::OneShot { fire_at } => format!(
            "Once on {}",
            fire_at
                .with_timezone(&Local)
                .format("%a %-d %b %Y at %H:%M")
        ),
    }
}

fn describe_cron(expr: &str) -> String {
    describe_common(expr).unwrap_or_else(|| {
        parse_cron(expr).map_or_else(
            |_| format!("cron {expr}"),
            |cron| cron.describe().trim_end_matches('.').to_string(),
        )
    })
}

/// Short phrases for the shapes people actually write; anything else falls
/// back to the cron library's own (accurate but wordy) description.
fn describe_common(expr: &str) -> Option<String> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    let [minute, hour, day, month, weekday] = fields.as_slice() else {
        return None;
    };
    let every_day = *day == "*" && *month == "*" && *weekday == "*";

    if every_day && *hour == "*" {
        if *minute == "*" {
            return Some("Every minute".to_string());
        }
        if let Some(step) = minute.strip_prefix("*/") {
            let n: u32 = step.parse().ok()?;
            return match n {
                1 => Some("Every minute".to_string()),
                _ if n > 0 && 60 % n == 0 => Some(format!("Every {n} minutes")),
                _ => None,
            };
        }
        let m: u32 = minute.parse().ok()?;
        return Some(if m == 0 {
            "Every hour".to_string()
        } else {
            format!("Every hour at :{m:02}")
        });
    }
    if every_day {
        if let Some(step) = hour.strip_prefix("*/") {
            let n: u32 = step.parse().ok()?;
            let m: u32 = minute.parse().ok()?;
            if n == 0 || 24 % n != 0 {
                return None;
            }
            let every = if n == 1 {
                "Every hour".to_string()
            } else {
                format!("Every {n} hours")
            };
            return Some(if m == 0 {
                every
            } else {
                format!("{every} at :{m:02}")
            });
        }
    }

    // One or more fixed times on some set of days.
    let m: u32 = minute.parse().ok()?;
    let hours: Vec<u32> = hour
        .split(',')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let times = join_words(
        &hours
            .iter()
            .map(|h| format!("{h:02}:{m:02}"))
            .collect::<Vec<_>>(),
    );

    if every_day {
        return Some(format!("Every day at {times}"));
    }
    if *day == "*" && *month == "*" {
        return Some(format!("{} at {times}", describe_days(weekday)?));
    }
    if *month == "*" && *weekday == "*" {
        let d: u32 = day.parse().ok()?;
        return Some(format!("Monthly on day {d} at {times}"));
    }
    None
}

fn describe_days(dow: &str) -> Option<String> {
    match dow.to_uppercase().as_str() {
        "1-5" | "MON-FRI" => return Some("Weekdays".to_string()),
        "0,6" | "6,0" | "6,7" | "6-7" | "SAT,SUN" => return Some("Weekends".to_string()),
        _ => {}
    }
    let names = dow
        .split(',')
        .map(|part| part.parse::<usize>().ok().and_then(|n| DAYS.get(n % 7)))
        .collect::<Option<Vec<_>>>()?;
    Some(format!(
        "Every {}",
        join_words(&names.iter().map(|s| (**s).to_string()).collect::<Vec<_>>())
    ))
}

fn join_words(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_shapes_read_naturally() {
        for (expr, expected) in [
            ("* * * * *", "Every minute"),
            ("*/15 * * * *", "Every 15 minutes"),
            ("0 * * * *", "Every hour"),
            ("0 */1 * * *", "Every hour"),
            ("0 */6 * * *", "Every 6 hours"),
            ("0 9 * * 1-5", "Weekdays at 09:00"),
            ("30 8,17 * * *", "Every day at 08:30 and 17:30"),
            ("0 10 * * 0,6", "Weekends at 10:00"),
            ("0 10 * * 1,3", "Every Monday and Wednesday at 10:00"),
            ("0 0 1 * *", "Monthly on day 1 at 00:00"),
        ] {
            assert_eq!(describe_cron(expr), expected, "{expr}");
        }
    }

    #[test]
    fn unusual_shapes_fall_back_to_the_full_description() {
        assert!(describe_cron("0 9 * * 1#2").contains("2nd Monday"));
    }
}
