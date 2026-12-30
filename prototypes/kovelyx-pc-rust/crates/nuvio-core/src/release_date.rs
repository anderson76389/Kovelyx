//! Episode release dates (`core/time/EpisodeReleaseDateParser`, `EpisodeReleaseDatePlatform`
//! and `CurrentDateProvider` on desktop).
//!
//! Zoned timestamps use their exact instant, plain dates are midnight UTC and timestamps without
//! a zone are read in the viewer's timezone. The local timezone is behind [`LocalZone`] so tests
//! can pin it.

use chrono::{Local, LocalResult, NaiveDate, TimeZone};
use regex::Regex;
use std::sync::LazyLock;

const MILLIS_PER_SECOND: i64 = 1_000;
const MILLIS_PER_MINUTE: i64 = 60 * MILLIS_PER_SECOND;
const MILLIS_PER_HOUR: i64 = 60 * MILLIS_PER_MINUTE;
const MILLIS_PER_DAY: i64 = 24 * MILLIS_PER_HOUR;

static ISO_DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").expect("regex"));
/// `(?<!\d)\d{4}-\d{2}-\d{2}(?!\d)`, without look-around: the digit neighbours are checked by hand.
static EMBEDDED_ISO_DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\d{4}-\d{2}-\d{2}").expect("regex"));
static ZONED_ISO_DATE_TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?(Z|[+-]\d{2}:?\d{2})$")
        .expect("regex")
});
static LOCAL_ISO_DATE_TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?$").expect("regex")
});

/// The viewer's timezone (`EpisodeReleaseDatePlatform`).
pub trait LocalZone {
    /// `localIsoDateAtEpochMs`: the local calendar date of an instant.
    fn local_iso_date_at(&self, epoch_ms: i64) -> Option<String>;
    /// `localDateTimeToEpochMs`: the instant of a local date and time.
    fn local_date_time_to_epoch_ms(
        &self,
        date: NaiveDate,
        hour: u32,
        minute: u32,
        second: u32,
        millis: u32,
    ) -> Option<i64>;
}

/// The system timezone (`ZoneId.systemDefault()`).
pub struct SystemZone;

impl LocalZone for SystemZone {
    fn local_iso_date_at(&self, epoch_ms: i64) -> Option<String> {
        Local
            .timestamp_millis_opt(epoch_ms)
            .single()
            .map(|time| time.date_naive().format("%Y-%m-%d").to_string())
    }

    fn local_date_time_to_epoch_ms(
        &self,
        date: NaiveDate,
        hour: u32,
        minute: u32,
        second: u32,
        millis: u32,
    ) -> Option<i64> {
        let naive = date.and_hms_milli_opt(hour, minute, second, millis)?;
        // `LocalDateTime.atZone` takes the earlier offset in an overlap and shifts a gap forward.
        match Local.from_local_datetime(&naive) {
            LocalResult::Single(time) | LocalResult::Ambiguous(time, _) => Some(time.timestamp_millis()),
            LocalResult::None => Local
                .from_local_datetime(&(naive + chrono::Duration::hours(1)))
                .earliest()
                .map(|time| time.timestamp_millis()),
        }
    }
}

/// `EpisodeReleaseDatePlatform.nowEpochMs`.
pub fn now_epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

/// `CurrentDateProvider.todayIsoDate`.
pub fn today_iso_date() -> String {
    Local::now().date_naive().format("%Y-%m-%d").to_string()
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `isoEpochDay`: days since 1970-01-01 of a proleptic Gregorian date.
pub fn epoch_day(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// `isoEpochDay(date)` for a `yyyy-MM-dd` already validated by [`parse_iso_calendar_date`].
pub fn iso_epoch_day(date: &str) -> Option<i64> {
    let year = date.get(0..4)?.parse().ok()?;
    let month = date.get(5..7)?.parse().ok()?;
    let day = date.get(8..10)?.parse().ok()?;
    Some(epoch_day(year, month, day))
}

/// `parseIsoCalendarDate`: a valid `yyyy-MM-dd`, or `None`.
pub fn parse_iso_calendar_date(value: &str) -> Option<String> {
    let date = value.trim();
    if !ISO_DATE.is_match(date) {
        return None;
    }
    let year: i64 = date[0..4].parse().ok()?;
    let month: i64 = date[5..7].parse().ok().filter(|month| (1..=12).contains(month))?;
    let day: i64 = date[8..10].parse().ok()?;
    (1..=days_in_month(year, month))
        .contains(&day)
        .then(|| date.to_owned())
}

struct DateTimeComponents {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    millisecond: i64,
}

impl DateTimeComponents {
    fn from_captures(captures: &regex::Captures<'_>) -> Option<Self> {
        let number = |index: usize| captures.get(index)?.as_str().parse::<i64>().ok();
        let year = number(1)?;
        let month = number(2).filter(|month| (1..=12).contains(month))?;
        let day = number(3)?;
        let hour = number(4).filter(|hour| (0..=23).contains(hour))?;
        let minute = number(5).filter(|minute| (0..=59).contains(minute))?;
        let second = number(6).filter(|second| (0..=59).contains(second))?;
        if !(1..=days_in_month(year, month)).contains(&day) {
            return None;
        }
        let millisecond = captures
            .get(7)
            .map(|fraction| {
                let digits: String = format!("{:0<3}", fraction.as_str()).chars().take(3).collect();
                digits.parse().unwrap_or(0)
            })
            .unwrap_or(0);
        Some(Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
            millisecond,
        })
    }

    fn to_utc_epoch_ms(&self) -> i64 {
        epoch_day(self.year, self.month, self.day) * MILLIS_PER_DAY
            + self.hour * MILLIS_PER_HOUR
            + self.minute * MILLIS_PER_MINUTE
            + self.second * MILLIS_PER_SECOND
            + self.millisecond
    }
}

fn parse_offset_ms(value: &str) -> Option<i64> {
    if value == "Z" {
        return Some(0);
    }
    let sign = match value.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let digits = value[1..].replace(':', "");
    if digits.len() != 4 {
        return None;
    }
    let hours: i64 = digits[0..2]
        .parse()
        .ok()
        .filter(|hours| (0..=23).contains(hours))?;
    let minutes: i64 = digits[2..4]
        .parse()
        .ok()
        .filter(|minutes| (0..=59).contains(minutes))?;
    Some(sign * (hours * MILLIS_PER_HOUR + minutes * MILLIS_PER_MINUTE))
}

/// `parseZonedIsoDateTimeToEpochMs`.
pub fn parse_zoned_iso_date_time_to_epoch_ms(value: &str) -> Option<i64> {
    let captures = ZONED_ISO_DATE_TIME.captures(value.trim())?;
    let components = DateTimeComponents::from_captures(&captures)?;
    let offset = parse_offset_ms(captures.get(8)?.as_str())?;
    Some(components.to_utc_epoch_ms() - offset)
}

fn parse_local_iso_date_time_to_epoch_ms(value: &str, zone: &dyn LocalZone) -> Option<i64> {
    let captures = LOCAL_ISO_DATE_TIME.captures(value)?;
    let components = DateTimeComponents::from_captures(&captures)?;
    let date = NaiveDate::from_ymd_opt(
        i32::try_from(components.year).ok()?,
        components.month as u32,
        components.day as u32,
    )?;
    zone.local_date_time_to_epoch_ms(
        date,
        components.hour as u32,
        components.minute as u32,
        components.second as u32,
        components.millisecond as u32,
    )
}

/// The first `yyyy-MM-dd` not touching other digits (`EmbeddedIsoDateRegex`).
fn embedded_iso_date(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    let mut start = 0;
    while let Some(found) = EMBEDDED_ISO_DATE.find_at(value, start) {
        let before = found.start().checked_sub(1).map(|index| bytes[index]);
        let after = bytes.get(found.end()).copied();
        if !before.is_some_and(|byte| byte.is_ascii_digit())
            && !after.is_some_and(|byte| byte.is_ascii_digit())
        {
            return Some(found.as_str());
        }
        start = found.start() + 1;
    }
    None
}

fn non_blank(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|value| !value.is_empty())
}

/// `parseEpisodeReleaseLocalDate`: timestamped releases become the viewer's calendar date; plain
/// dates are kept as supplied.
pub fn parse_episode_release_local_date_in(raw: Option<&str>, zone: &dyn LocalZone) -> Option<String> {
    let value = non_blank(raw)?;
    if let Some(date) = parse_iso_calendar_date(value) {
        return Some(date);
    }
    if let Some(epoch_ms) = parse_zoned_iso_date_time_to_epoch_ms(value) {
        return zone.local_iso_date_at(epoch_ms);
    }
    if parse_local_iso_date_time_to_epoch_ms(value, zone).is_some() {
        return value.get(0..10).and_then(parse_iso_calendar_date);
    }
    embedded_iso_date(value).and_then(parse_iso_calendar_date)
}

/// `parseEpisodeReleaseEpochMs`.
pub fn parse_episode_release_epoch_ms_in(raw: Option<&str>, zone: &dyn LocalZone) -> Option<i64> {
    let value = non_blank(raw)?;
    parse_zoned_iso_date_time_to_epoch_ms(value)
        .or_else(|| parse_local_iso_date_time_to_epoch_ms(value, zone))
        .or_else(|| {
            parse_iso_calendar_date(value)
                .or_else(|| embedded_iso_date(value).and_then(parse_iso_calendar_date))
                .and_then(|date| iso_epoch_day(&date))
                .map(|day| day * MILLIS_PER_DAY)
        })
}

/// `isEpisodeReleaseAired`: `None` when the value carries no date.
pub fn is_episode_release_aired_in(
    raw: Option<&str>,
    now_epoch_ms: i64,
    zone: &dyn LocalZone,
) -> Option<bool> {
    parse_episode_release_epoch_ms_in(raw, zone).map(|release| release <= now_epoch_ms)
}

/// [`is_episode_release_aired_in`] in the system timezone.
pub fn is_episode_release_aired(raw: Option<&str>, now_epoch_ms: i64) -> Option<bool> {
    is_episode_release_aired_in(raw, now_epoch_ms, &SystemZone)
}

/// `MetaPreview.isUnreleased`: a dated release that has not aired, else a `releaseInfo` date
/// that has not aired or a release year newer than `today_iso_date`'s year.
pub fn is_unreleased(
    raw_release_date: Option<&str>,
    release_info: Option<&str>,
    today_iso_date: &str,
    now_epoch_ms: i64,
) -> bool {
    if let Some(raw) = raw_release_date.map(str::trim).filter(|value| !value.is_empty())
        && let Some(has_aired) = is_episode_release_aired(Some(raw), now_epoch_ms)
    {
        return !has_aired;
    }
    let Some(info) = release_info else {
        return false;
    };
    let info = info.trim();
    if let Some(has_aired) = is_episode_release_aired(Some(info), now_epoch_ms) {
        return !has_aired;
    }
    let Some(release_year) = release_year_in(info) else {
        return false;
    };
    let Some(current_year) = today_iso_date
        .get(0..4)
        .and_then(|value| value.parse::<i32>().ok())
    else {
        return false;
    };
    release_year > current_year
}

fn release_year_in(value: &str) -> Option<i32> {
    let chars: Vec<char> = value.chars().collect();
    let alphanumeric = |ch: char| ch.is_alphanumeric();
    for start in 0..chars.len().saturating_sub(3) {
        if start > 0 && alphanumeric(chars[start - 1]) {
            continue;
        }
        let end = start + 4;
        if end < chars.len() && alphanumeric(chars[end]) {
            continue;
        }
        let token: String = chars[start..end].iter().collect();
        if (token.starts_with("19") || token.starts_with("20"))
            && let Ok(year) = token.parse::<i32>()
        {
            return Some(year);
        }
    }
    None
}

/// `daysUntilEpisodeRelease`.
pub fn days_until_episode_release_in(
    today_iso_date: &str,
    released: Option<&str>,
    zone: &dyn LocalZone,
) -> Option<i64> {
    let start = parse_iso_calendar_date(today_iso_date.trim())?;
    let target = parse_episode_release_local_date_in(released, zone)?;
    Some(iso_epoch_day(&target)? - iso_epoch_day(&start)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixed UTC+2 zone.
    struct PlusTwo;

    impl LocalZone for PlusTwo {
        fn local_iso_date_at(&self, epoch_ms: i64) -> Option<String> {
            let day = (epoch_ms + 2 * MILLIS_PER_HOUR).div_euclid(MILLIS_PER_DAY);
            let date = NaiveDate::from_ymd_opt(1970, 1, 1)? + chrono::Duration::days(day);
            Some(date.format("%Y-%m-%d").to_string())
        }

        fn local_date_time_to_epoch_ms(
            &self,
            date: NaiveDate,
            hour: u32,
            minute: u32,
            second: u32,
            millis: u32,
        ) -> Option<i64> {
            let utc = date
                .and_hms_milli_opt(hour, minute, second, millis)?
                .and_utc()
                .timestamp_millis();
            Some(utc - 2 * MILLIS_PER_HOUR)
        }
    }

    #[test]
    fn calendar_dates_are_validated() {
        assert_eq!(
            parse_iso_calendar_date(" 2024-02-29 ").as_deref(),
            Some("2024-02-29")
        );
        assert_eq!(parse_iso_calendar_date("2023-02-29"), None);
        assert_eq!(parse_iso_calendar_date("2024-13-01"), None);
        assert_eq!(parse_iso_calendar_date("2024-1-01"), None);
        assert_eq!(iso_epoch_day("1970-01-02"), Some(1));
        assert_eq!(epoch_day(1969, 12, 31), -1);
    }

    #[test]
    fn zoned_timestamps_use_their_offset_and_fraction() {
        assert_eq!(
            parse_zoned_iso_date_time_to_epoch_ms("1970-01-01T00:00:01.5Z"),
            Some(1_500)
        );
        assert_eq!(
            parse_zoned_iso_date_time_to_epoch_ms("1970-01-01T02:00:00+0200"),
            Some(0)
        );
        assert_eq!(
            parse_zoned_iso_date_time_to_epoch_ms("1970-01-01T00:00:00-01:30"),
            Some(5_400_000)
        );
        assert_eq!(
            parse_zoned_iso_date_time_to_epoch_ms("1970-01-01T24:00:00Z"),
            None
        );
        assert_eq!(parse_zoned_iso_date_time_to_epoch_ms("1970-01-01T00:00:00"), None);
    }

    #[test]
    fn release_instants_follow_the_upstream_order() {
        let zone = PlusTwo;
        let at = |raw: &str| parse_episode_release_epoch_ms_in(Some(raw), &zone);
        assert_eq!(at("2024-01-02T00:00:00.000Z"), Some(1_704_153_600_000));
        // No zone: the viewer's timezone (UTC+2).
        assert_eq!(at("2024-01-02T02:00:00"), Some(1_704_153_600_000));
        // Plain or embedded dates: midnight UTC.
        assert_eq!(at("2024-01-02"), Some(1_704_153_600_000));
        assert_eq!(at("Aired 2024-01-02 (US)"), Some(1_704_153_600_000));
        assert_eq!(at("12024-01-02"), None);
        assert_eq!(parse_episode_release_epoch_ms_in(Some("  "), &zone), None);
        assert_eq!(
            is_episode_release_aired_in(Some("2024-01-02"), 1_704_153_600_000, &zone),
            Some(true)
        );
        assert_eq!(
            is_episode_release_aired_in(Some("2024-01-02"), 1_704_153_599_999, &zone),
            Some(false)
        );
        assert_eq!(is_episode_release_aired_in(Some("TBA"), 0, &zone), None);
    }

    #[test]
    fn unreleased_filter_uses_dates_then_release_year() {
        let today = "2026-01-01";
        let now = 1_800_000_000_000;
        assert!(is_unreleased(Some("2099-01-01"), None, today, now));
        assert!(!is_unreleased(Some("2020-01-01"), None, today, now));
        assert!(is_unreleased(None, Some("2027"), today, now));
        assert!(!is_unreleased(None, Some("2026"), today, now));
        assert!(is_unreleased(None, Some("2028-05-05"), today, now));
        assert!(!is_unreleased(None, Some("Released 2024"), today, now));
    }

    #[test]
    fn local_dates_and_day_counts_use_the_viewers_calendar() {
        let zone = PlusTwo;
        assert_eq!(
            parse_episode_release_local_date_in(Some("2024-01-01T23:00:00Z"), &zone).as_deref(),
            Some("2024-01-02")
        );
        assert_eq!(
            parse_episode_release_local_date_in(Some("2024-01-01T23:00:00"), &zone).as_deref(),
            Some("2024-01-01")
        );
        assert_eq!(
            days_until_episode_release_in("2024-01-01", Some("2024-01-08"), &zone),
            Some(7)
        );
        assert_eq!(
            days_until_episode_release_in("2024-01-01", Some("x"), &zone),
            None
        );
    }
}
