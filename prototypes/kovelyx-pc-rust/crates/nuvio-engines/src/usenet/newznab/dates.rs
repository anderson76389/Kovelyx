//! `NewznabDates.kt`: reads the dates indexers give releases.

use std::sync::LazyLock;

use regex::Regex;

static ISO_DAY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})$").expect("iso day"));
static RFC_1123: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:[a-z]{3},\s*)?(\d{1,2})\s+([a-z]{3})\s+(\d{4})\s+(\d{2}):(\d{2})(?::(\d{2}))?\s+(GMT|[+-]\d{4})$",
    )
    .expect("rfc 1123")
});
const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// `parse`: `value` in epoch milliseconds — an RFC 1123 date (pubDate, usenetdate), an ISO 8601
/// instant, or a count of epoch seconds or milliseconds. `None` when it is none of them.
pub fn parse(value: &str) -> Option<i64> {
    rfc1123(value)
        .or_else(|| {
            chrono::DateTime::parse_from_rfc3339(value)
                .ok()
                .map(|at| at.timestamp_millis())
        })
        .or_else(|| {
            value
                .parse::<i64>()
                .ok()
                .filter(|seconds| *seconds > 0 && *seconds < i64::MAX / 1000)
                .map(|count| {
                    if count < 100_000_000_000 {
                        count * 1000
                    } else {
                        count
                    }
                })
        })
}

/// `rfc1123`: as java.time's RFC_1123_DATE_TIME reads it — an optional day name, GMT or a +HHMM offset.
pub fn rfc1123(value: &str) -> Option<i64> {
    let captures = RFC_1123.captures(value.trim())?;
    let day: i32 = captures[1].parse().ok()?;
    let month = MONTHS
        .iter()
        .position(|month| *month == captures[2].to_lowercase())? as i32
        + 1;
    let year: i32 = captures[3].parse().ok()?;
    let hour: i64 = captures[4].parse().ok()?;
    let minute: i64 = captures[5].parse().ok()?;
    let second: i64 = captures
        .get(6)
        .map_or(Some(0), |second| second.as_str().parse().ok())?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    if !(1..=days_in(year, month)).contains(&day) {
        return None;
    }
    let zone = &captures[7];
    let offset_minutes: i64 = if zone.eq_ignore_ascii_case("GMT") {
        0
    } else {
        let sign = if zone.starts_with('-') { -1 } else { 1 };
        let hours: i64 = zone[1..3].parse().ok()?;
        let minutes: i64 = zone[3..5].parse().ok()?;
        if hours > 18 || minutes > 59 {
            return None;
        }
        sign * (hours * 60 + minutes)
    };
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3600 + minute * 60 + second - offset_minutes * 60) * 1000)
}

/// `day`: an ISO 8601 calendar day ("2025-11-21") at its UTC midnight.
pub fn day(value: &str) -> Option<i64> {
    let captures = ISO_DAY.captures(value)?;
    let year: i32 = captures[1].parse().ok()?;
    let month: i32 = captures[2].parse().ok()?;
    let day: i32 = captures[3].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=days_in(year, month)).contains(&day) {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400_000)
}

fn days_in(year: i32, month: i32) -> i32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's days_from_civil).
fn days_from_civil(year: i32, month: i32, day: i32) -> i64 {
    let y = i64::from(if month <= 2 { year - 1 } else { year });
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let year_of_era = y - era * 400;
    let month = i64::from(month);
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_rfc1123_iso_and_epoch_dates() {
        assert_eq!(
            rfc1123("Sat, 01 Feb 2025 10:00:00 +0100"),
            Some(1_738_400_400_000)
        );
        assert_eq!(rfc1123("1 Feb 2025 09:00 GMT"), Some(1_738_400_400_000));
        assert_eq!(rfc1123("30 Feb 2025 09:00:00 GMT"), None);
        assert_eq!(parse("2025-02-01T09:00:00Z"), Some(1_738_400_400_000));
        assert_eq!(parse("1738400400"), Some(1_738_400_400_000));
        assert_eq!(parse("1738400400000"), Some(1_738_400_400_000));
        assert_eq!(parse("-5"), None);
        assert_eq!(day("2025-11-21"), Some(1_763_683_200_000));
        assert_eq!(day("2025-02-29"), None);
    }
}
