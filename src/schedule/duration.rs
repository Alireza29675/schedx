//! Human duration parsing: `90s`, `5m`, `1h30m`, `2 hours`, `1 day and 6 hours`.

/// Longest duration accepted anywhere (10 years) — keeps date arithmetic
/// far away from overflow.
pub const MAX_SECONDS: u64 = 10 * 365 * 86_400;

/// Parse a duration into seconds. `None` when `input` is not a duration.
pub fn parse_seconds(input: &str) -> Option<u64> {
    let lower = input.trim().to_lowercase();
    let mut rest = lower.as_str();
    let mut total: u64 = 0;
    let mut parts = 0;

    while !rest.is_empty() {
        rest = rest.trim_start_matches([' ', ',']);
        if parts > 0 {
            rest = rest.strip_prefix("and ").unwrap_or(rest).trim_start();
        }
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits == 0 {
            return None;
        }
        let value: u64 = rest[..digits].parse().ok()?;
        rest = rest[digits..].trim_start();

        let letters = rest.len()
            - rest
                .trim_start_matches(|c: char| c.is_ascii_lowercase())
                .len();
        total = total.checked_add(value.checked_mul(unit_seconds(&rest[..letters])?)?)?;
        rest = rest[letters..].trim_start();
        parts += 1;
    }

    (parts > 0).then_some(total)
}

pub fn unit_seconds(unit: &str) -> Option<u64> {
    Some(match unit {
        "s" | "sec" | "secs" | "second" | "seconds" => 1,
        "m" | "min" | "mins" | "minute" | "minutes" => 60,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3_600,
        "d" | "day" | "days" => 86_400,
        "w" | "week" | "weeks" => 604_800,
        _ => return None,
    })
}

/// Parse a timeout or delay flag: a plain number is seconds, otherwise a
/// duration such as `30m`. `0` (or `none`) means "no limit".
pub fn parse_flag(input: &str) -> Result<u64, String> {
    let trimmed = input.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Ok(0);
    }
    let seconds = trimmed
        .parse::<u64>()
        .ok()
        .or_else(|| parse_seconds(trimmed))
        .ok_or_else(|| format!("'{input}' is not a duration (examples: 90, 90s, 30m, 1h30m)"))?;
    if seconds > MAX_SECONDS {
        return Err(format!("'{input}' is too long (maximum 10 years)"));
    }
    Ok(seconds)
}

/// Render seconds compactly and losslessly: `1h 30m`, `45s`.
pub fn format_seconds(mut seconds: u64) -> String {
    if seconds == 0 {
        return "0s".to_string();
    }
    let mut parts = Vec::new();
    for (size, label) in [(86_400, "d"), (3_600, "h"), (60, "m"), (1, "s")] {
        if seconds >= size {
            parts.push(format!("{}{label}", seconds / size));
            seconds %= size;
        }
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_short_long_and_compound_forms() {
        for (input, expected) in [
            ("90s", 90),
            ("5m", 300),
            ("1h30m", 5_400),
            ("1h 30m", 5_400),
            ("2 hours", 7_200),
            ("1 day and 6 hours", 108_000),
            ("1W", 604_800),
        ] {
            assert_eq!(parse_seconds(input), Some(expected), "{input}");
        }
    }

    #[test]
    fn rejects_non_durations() {
        for input in ["", "5", "h", "5x", "5m!", "-5m", "99999999999999999999d"] {
            assert_eq!(parse_seconds(input), None, "{input}");
        }
    }

    #[test]
    fn formats_losslessly() {
        assert_eq!(format_seconds(5_400), "1h 30m");
        assert_eq!(format_seconds(90_061), "1d 1h 1m 1s");
        assert_eq!(format_seconds(0), "0s");
    }
}
