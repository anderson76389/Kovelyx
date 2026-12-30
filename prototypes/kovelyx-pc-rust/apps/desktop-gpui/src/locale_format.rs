//! Safe substitution for the small subset of release positional resource placeholders we use.
use gpui::App;
use std::fmt::Write as _;

#[path = "locale_dates.rs"]
mod dates;
pub(crate) use dates::{Moment, Skeleton, date_text, first_weekday, moment_text};

pub(crate) enum Arg<'a> {
    Number(i32),
    Text(&'a str),
}

pub(crate) fn text(cx: &App, key: &str, english: &'static str, args: &[Arg<'_>]) -> String {
    format_pattern(crate::locale::tr(cx, key, english), args)
        .or_else(|| format_pattern(english, args))
        .unwrap_or_else(|| english.to_owned())
}

/// What the shared code says, in the interface's language: it names a text and what is missing in it
/// (`nuvio_core::ui_text`), possibly inside of a longer message.
pub(crate) fn message(cx: &App, raw: &str) -> String {
    resolved(raw, |key| Some(crate::locale::resource(cx, key, "")))
}
/// The same away from the interface.
pub(crate) fn spoken(raw: &str) -> String {
    resolved(raw, crate::locale::spoken)
}
/// A release resource with what is missing in it, away from the interface.
pub(crate) fn spoken_text(key: &str, args: &[Arg<'_>]) -> String {
    let pattern = crate::locale::spoken(key).unwrap_or(key);
    format_pattern(pattern, args).unwrap_or_else(|| pattern.to_owned())
}
fn resolved(raw: &str, find: impl Fn(&str) -> Option<&'static str>) -> String {
    use nuvio_core::ui_text::{END, SEPARATOR, START};
    let mut shown = String::new();
    let mut rest = raw;
    while let Some((before, (named, after))) = rest
        .split_once(START)
        .and_then(|(before, rest)| Some((before, rest.split_once(END)?)))
    {
        shown.push_str(before);
        let mut parts = named.split(SEPARATOR);
        let key = parts.next().unwrap_or_default();
        let args: Vec<_> = parts
            .map(|part| part.parse().map_or(Arg::Text(part), Arg::Number))
            .collect();
        match find(key).filter(|pattern| !pattern.is_empty()) {
            None => shown.push_str(key),
            Some(pattern) => {
                shown.push_str(&format_pattern(pattern, &args).unwrap_or_else(|| pattern.to_owned()))
            }
        }
        rest = after;
    }
    shown.push_str(rest);
    shown
}

fn format_pattern(pattern: &str, args: &[Arg<'_>]) -> Option<String> {
    let mut result = String::new();
    let mut remaining = pattern;
    let mut used = vec![false; args.len()];
    while let Some(percent) = remaining.find('%') {
        result.push_str(&remaining[..percent]);
        remaining = &remaining[percent + 1..];
        if let Some(rest) = remaining.strip_prefix('%') {
            result.push('%');
            remaining = rest;
            continue;
        }
        // Some texts have a percent sign of their own that is not doubled.
        if !remaining.starts_with(|next: char| next.is_ascii_digit()) {
            result.push('%');
            continue;
        }
        let (position, rest) = remaining.split_once('$')?;
        let index = position.parse::<usize>().ok()?.checked_sub(1)?;
        match (args.get(index)?, rest.as_bytes().first()?) {
            (Arg::Number(value), b'd' | b's') => write!(&mut result, "{value}").ok()?,
            (Arg::Text(value), b's') => result.push_str(value),
            _ => return None,
        }
        used[index] = true;
        remaining = &rest[1..];
    }
    result.push_str(remaining);
    used.iter().all(|value| *value).then_some(result)
}

/// `formatReleaseDateForDisplay`: a date as `d MMMM y` in the interface language, and anything
/// that is no date, such as a year, as it came.
pub(crate) fn release_date(cx: &App, raw: &str) -> String {
    let date = nuvio_core::release_date::parse_episode_release_local_date_in(
        Some(raw),
        &nuvio_core::release_date::SystemZone,
    );
    let parts = date.as_deref().and_then(|date| {
        let mut parts = date.splitn(3, '-').map(|part| part.parse::<i32>().ok());
        Some((parts.next()??, parts.next()??, parts.next()??))
    });
    let Some((year, month @ 1..=12, day)) = parts else {
        return raw.to_owned();
    };
    let (key, english) = MONTHS[month as usize - 1];
    long_date(
        crate::locale::code(cx),
        year,
        month,
        crate::locale::tr(cx, key, english),
        day,
    )
}

/// `formatShortReleaseDate`: `d MMM`, with the year when it is not this one.
pub(crate) fn short_release_date(cx: &App, raw: &str, today: &str) -> String {
    let date = nuvio_core::release_date::parse_episode_release_local_date_in(
        Some(raw),
        &nuvio_core::release_date::SystemZone,
    );
    let Some(date) = date else { return raw.to_owned() };
    let mut parts = date
        .splitn(3, '-')
        .map(|part| part.parse::<usize>().unwrap_or_default());
    let (Some(year), Some(month @ 1..=12), Some(day)) = (parts.next(), parts.next(), parts.next()) else {
        return raw.to_owned();
    };
    let (key, english) = SHORT_MONTHS[month - 1];
    let month = crate::locale::tr(cx, key, english);
    if today.starts_with(&format!("{year:04}")) {
        format!("{day} {month}")
    } else {
        format!("{day} {month} {year}")
    }
}

/// `formatCompactReleaseDate`: `d MMM y`.
pub(crate) fn compact_release_date(cx: &App, raw: &str) -> String {
    short_release_date(cx, raw, "")
}

/// `localizedEpisodeTitle`: `Episode 4` is no title, so its word follows the language.
pub(crate) fn episode_name(cx: &App, title: &str, episode: Option<i32>) -> String {
    let title = title.trim();
    let number = title
        .get(..7)
        .filter(|word| word.eq_ignore_ascii_case("episode"))
        .and_then(|_| title[7..].trim().parse::<i32>().ok())
        .map(|number| {
            if number > 0 {
                number
            } else {
                episode.unwrap_or(number)
            }
        });
    let word = |number| {
        let word = crate::locale::tr(cx, "streams_episode_fallback_title", "Episode");
        format!("{word} {number}")
    };
    number.map_or_else(|| title.to_owned(), word)
}

/// A text with one form for a single thing and another for the rest. The dictionaries keep both
/// under one key, and `build.rs` splits them.
pub(crate) fn plural(cx: &App, keys: [&str; 2], english: [&'static str; 2], count: i32) -> String {
    let form = usize::from(count != 1);
    text(cx, keys[form], english[form], &[Arg::Number(count)])
}

/// `formatRuntimeForDisplay`.
pub(crate) fn runtime(cx: &App, raw: &str) -> Option<String> {
    let Some(minutes) = nuvio_core::meta::parse_runtime_minutes(Some(raw)) else {
        return Some(raw.to_owned());
    };
    runtime_minutes(cx, minutes)
}
/// `formatRuntimeFromMinutes`.
pub(crate) fn runtime_minutes(cx: &App, minutes: i32) -> Option<String> {
    let (hours, minutes) = (minutes / 60, minutes % 60);
    Some(match (hours, minutes) {
        (0, 0) => return None,
        (0, m) => text(cx, "details_runtime_minutes_only", "%1$dm", &[Arg::Number(m)]),
        (h, 0) => text(cx, "details_runtime_hours_only", "%1$dh", &[Arg::Number(h)]),
        (h, m) => text(
            cx,
            "details_runtime_hours_minutes",
            "%1$dh %2$dm",
            &[Arg::Number(h), Arg::Number(m)],
        ),
    })
}

/// `localizedMediaStatusLabel`: whether a film or series is out, over or still to come.
pub(crate) fn media_status(cx: &App, raw: &str, series: bool) -> String {
    let kind = if series { "series" } else { "movie" };
    let label =
        status(raw).map(|(key, english)| crate::locale::tr(cx, &format!("{kind}_status_{key}"), english));
    label.unwrap_or(raw).to_owned()
}

/// The end of the label's key, and the label in English.
fn status(raw: &str) -> Option<(&'static str, &'static str)> {
    Some(match raw.to_lowercase().as_str() {
        "ended" => ("ended", "Ended"),
        "continuing" | "returning series" => ("continuing", "Ongoing"),
        "current" => ("current", "Current"),
        "cancelled" | "canceled" => ("cancelled", "Cancelled"),
        "released" => ("released", "Released"),
        "planned" => ("planned", "Planned"),
        "rumored" => ("rumored", "Rumored"),
        "in production" => ("in_production", "In Production"),
        "post production" => ("post_production", "Post Production"),
        _ => return None,
    })
}

const SHORT_MONTHS: [(&str, &str); 12] = [
    ("date_month_short_jan", "Jan"),
    ("date_month_short_feb", "Feb"),
    ("date_month_short_mar", "Mar"),
    ("date_month_short_apr", "Apr"),
    ("date_month_short_may", "May"),
    ("date_month_short_jun", "Jun"),
    ("date_month_short_jul", "Jul"),
    ("date_month_short_aug", "Aug"),
    ("date_month_short_sep", "Sep"),
    ("date_month_short_oct", "Oct"),
    ("date_month_short_nov", "Nov"),
    ("date_month_short_dec", "Dec"),
];

const MONTHS: [(&str, &str); 12] = [
    ("date_month_january", "January"),
    ("date_month_february", "February"),
    ("date_month_march", "March"),
    ("date_month_april", "April"),
    ("date_month_may", "May"),
    ("date_month_june", "June"),
    ("date_month_july", "July"),
    ("date_month_august", "August"),
    ("date_month_september", "September"),
    ("date_month_october", "October"),
    ("date_month_november", "November"),
    ("date_month_december", "December"),
];

/// The order and joining words of a long date. The months are the dictionaries' own names, so the
/// languages that decline them after a number show the plain form.
fn long_date(code: &str, year: i32, month: i32, name: &str, day: i32) -> String {
    let small = || name.to_lowercase();
    match code {
        "en" => format!("{name} {day}, {year}"),
        "ja" | "zh" | "zh-Hant" => format!("{year}年{month}月{day}日"),
        "es" | "pt" | "pt-BR" => format!("{day} de {} de {year}", small()),
        "de" => format!("{day}. {name} {year}"),
        "cs" | "nb" | "sk" | "sl" => format!("{day}. {} {year}", small()),
        "hr" => format!("{day}. {} {year}.", small()),
        "hu" => format!("{year}. {} {day}.", small()),
        "bg" | "ru" => format!("{day} {} {year} г.", small()),
        "uk" => format!("{day} {} {year} р.", small()),
        "vi" | "bn" | "ta" => format!("{day} {}, {year}", small()),
        "fr" | "it" | "nl" | "pl" | "ro" => format!("{day} {} {year}", small()),
        _ => format!("{day} {name} {year}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_dates_follow_the_language() {
        assert_eq!(long_date("en", 2026, 1, "January", 5), "January 5, 2026");
        assert_eq!(long_date("pt", 2026, 1, "Janeiro", 5), "5 de janeiro de 2026");
        assert_eq!(long_date("de", 2026, 1, "Januar", 5), "5. Januar 2026");
        assert_eq!(long_date("hu", 2026, 1, "január", 5), "2026. január 5.");
        assert_eq!(long_date("zh", 2026, 1, "1月", 5), "2026年1月5日");
        assert_eq!(long_date("tr", 2026, 1, "Ocak", 5), "5 Ocak 2026");
    }
    #[test]
    fn release_caption_templates_reorder_but_do_not_reparse_provider_content() {
        let args = [Arg::Number(1), Arg::Number(42), Arg::Text("Provider title %1$d")];
        assert_eq!(
            format_pattern("%3$s — E%2$d/S%1$d", &args).as_deref(),
            Some("Provider title %1$d — E42/S1"),
        );
        assert!(format_pattern("%3$s — E%3$d/S%1$d", &args).is_none());
        assert!(format_pattern("E%2$d/S%1$d", &args).is_none());
        assert!(format_pattern("E%0$d", &args).is_none());
        assert_eq!(format_pattern("100%%", &[]).as_deref(), Some("100%"));
        assert_eq!(
            format_pattern("Resume from %1$d%", &args[1..2]).as_deref(),
            Some("Resume from 42%"),
        );
    }
}
