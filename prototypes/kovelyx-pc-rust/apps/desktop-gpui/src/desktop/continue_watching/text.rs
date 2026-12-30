//! The words on a Continue Watching card (`continueWatchingCardText.ts`, `AirDateUtils.kt`).
use super::Item;
use crate::{
    locale::tr,
    locale_format::{Arg, plural, short_release_date, text},
};
use gpui::App;
use nuvio_core::release_date::{
    SystemZone, days_until_episode_release_in, is_episode_release_aired, today_iso_date,
};

/// What a badge announces, which decides its color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Plain,
    Premiere,
    Season,
    Episode,
}
impl Tone {
    pub(super) fn of(item: &Item) -> Self {
        if item.is_premiere {
            Self::Premiere
        } else if item.is_new_season_release {
            Self::Season
        } else if item.is_release_alert {
            Self::Episode
        } else {
            Self::Plain
        }
    }
    pub(super) fn color(self) -> Option<u32> {
        match self {
            Self::Plain => None,
            Self::Premiere => Some(0x7c3aed),
            Self::Season => Some(0xb45309),
            Self::Episode => Some(0x1d4ed8),
        }
    }
}

pub(super) fn is_cloud(item: &Item) -> bool {
    item.parent_meta_type.eq_ignore_ascii_case("cloud")
}

/// How far away a release is, for the texts below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Away {
    Out,
    Today,
    Tomorrow,
    Days(i32),
    Later,
}
fn away(released: &str, now: i64) -> Option<Away> {
    if is_episode_release_aired(Some(released), now) == Some(true) {
        return Some(Away::Out);
    }
    Some(
        match days_until_episode_release_in(&today_iso_date(), Some(released), &SystemZone)? {
            days if days < 0 => Away::Out,
            0 => Away::Today,
            1 => Away::Tomorrow,
            days @ 2..=7 => Away::Days(days as i32),
            _ => Away::Later,
        },
    )
}

fn premiere(item: &Item, cx: &App) -> Option<String> {
    let released = item
        .released
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())?;
    Some(match away(released, crate::services::now())? {
        Away::Out => tr(cx, "cw_premiere", "Premiere").into(),
        Away::Today => tr(cx, "cw_premiere_today", "Premieres Today").into(),
        Away::Tomorrow => tr(cx, "cw_premiere_tomorrow", "Premieres Tomorrow").into(),
        Away::Days(days) => plural(
            cx,
            ["cw_premiere_in_days.one", "cw_premiere_in_days.other"],
            ["Premieres in %1$d Day", "Premieres in %1$d Days"],
            days,
        ),
        Away::Later => {
            let date = short_release_date(cx, released, &today_iso_date());
            text(cx, "cw_premiere_date", "Premieres %1$s", &[Arg::Text(&date)])
        }
    })
}

/// When the episode airs; a poster has room for the short form only.
pub(in crate::desktop) fn air_date(released: &str, short: bool, cx: &App) -> Option<String> {
    let released = Some(released.trim()).filter(|raw| !raw.is_empty())?;
    Some(match away(released, crate::services::now())? {
        Away::Out => return None,
        Away::Today if short => tr(cx, "cw_airs_today_short", "Today").into(),
        Away::Today => tr(cx, "cw_airs_today", "Airs today").into(),
        Away::Tomorrow if short => tr(cx, "cw_airs_tomorrow_short", "Tomorrow").into(),
        Away::Tomorrow => tr(cx, "cw_airs_tomorrow", "Airs tomorrow").into(),
        Away::Days(days) if short => plural(
            cx,
            ["cw_airs_in_days_short.one", "cw_airs_in_days_short.other"],
            ["In %1$d day", "In %1$d days"],
            days,
        ),
        Away::Days(days) => plural(
            cx,
            ["cw_airs_in_days.one", "cw_airs_in_days.other"],
            ["Airs in %1$d Day", "Airs in %1$d Days"],
            days,
        ),
        Away::Later => {
            let date = short_release_date(cx, released, &today_iso_date());
            if short {
                text(cx, "cw_airs_date_short", "%1$s", &[Arg::Text(&date)])
            } else {
                text(cx, "cw_airs_date", "Airs %1$s", &[Arg::Text(&date)])
            }
        }
    })
}

/// The date of an episode that has not been started, which also stands in for its missing title.
pub(super) fn card_date(item: &Item, cx: &App) -> Option<String> {
    if item.is_premiere {
        premiere(item, cx)
    } else if item.progress_fraction <= 0. && episode_code(item, cx).is_some() {
        air_date(item.released.as_deref()?, false, cx)
    } else {
        None
    }
}

fn watched_percent(item: &Item) -> String {
    let count = (item.progress_fraction * 100.).round().clamp(1., 99.) as u32;
    format!("{count}%")
}
pub(super) fn watched(item: &Item, cx: &App) -> String {
    let share = watched_percent(item);
    text(
        cx,
        "home_continue_watching_watched",
        "%1$s watched",
        &[Arg::Text(&share)],
    )
}

fn alert(item: &Item, cx: &App) -> Option<String> {
    item.is_release_alert.then(|| {
        if item.is_new_season_release {
            tr(cx, "cw_new_season", "New Season").into()
        } else {
            tr(cx, "cw_new_episode", "New Episode").into()
        }
    })
}

/// The badge of a wide picture: the time left, or what makes the episode news.
pub(super) fn card_badge(item: &Item, cx: &App) -> String {
    if item.progress_fraction > 0. {
        if item.duration_ms <= 0 {
            return watched(item, cx);
        }
        let position = if item.resume_position_ms > 0 {
            item.resume_position_ms
        } else {
            (item.duration_ms as f32 * item.progress_fraction.clamp(0., 1.)) as i64
        };
        let left = (item.duration_ms.saturating_sub(position).max(0) / 60_000).max(1) as i32;
        return if left < 60 {
            text(
                cx,
                "home_continue_watching_minutes_left",
                "%1$dm left",
                &[Arg::Number(left)],
            )
        } else {
            text(
                cx,
                "home_continue_watching_hours_minutes_left",
                "%1$dh %2$dm left",
                &[Arg::Number(left / 60), Arg::Number(left % 60)],
            )
        };
    }
    if item.is_premiere {
        return card_date(item, cx).unwrap_or_else(|| tr(cx, "cw_premiere", "Premiere").into());
    }
    alert(item, cx)
        .or_else(|| card_date(item, cx))
        .unwrap_or_else(|| tr(cx, "home_continue_watching_up_next", "Next Up").into())
}

/// The badge of the other two styles, for an episode that has not been started.
pub(super) fn status_badge(item: &Item, short: bool, cx: &App) -> Option<String> {
    if item.progress_fraction > 0. || episode_code(item, cx).is_none() {
        return None;
    }
    Some(if item.is_premiere {
        premiere(item, cx).unwrap_or_else(|| tr(cx, "cw_premiere", "Premiere").into())
    } else {
        alert(item, cx)
            .or_else(|| air_date(item.released.as_deref()?, short, cx))
            .unwrap_or_else(|| tr(cx, "home_continue_watching_up_next", "Next Up").into())
    })
}

pub(super) fn episode_code(item: &Item, cx: &App) -> Option<String> {
    let (season, episode) = item.season_number.zip(item.episode_number)?;
    Some(text(
        cx,
        "streams_episode_badge",
        "S%1$d E%2$d",
        &[Arg::Number(season), Arg::Number(episode)],
    ))
}

fn kind(item: &Item, cx: &App) -> &'static str {
    if is_cloud(item) {
        tr(cx, "library_source_cloud", "Cloud")
    } else {
        tr(cx, "media_movie", "Movie")
    }
}
pub(super) fn meta_line(item: &Item, cx: &App) -> String {
    episode_code(item, cx).unwrap_or_else(|| kind(item, cx).to_owned())
}

pub(super) fn episode_title(item: &Item, cx: &App) -> Option<String> {
    let title = item
        .episode_title
        .as_deref()
        .filter(|title| !title.trim().is_empty())?;
    Some(crate::locale_format::episode_name(cx, title, None))
}

/// The line under the title in the actions.
pub(super) fn subtitle(item: &Item, cx: &App) -> String {
    let base = meta_line(item, cx);
    match episode_title(item, cx) {
        Some(title) => format!("{base} • {title}"),
        None => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_is_counted_in_days_for_a_week() {
        let today = nuvio_core::release_date::iso_epoch_day(&today_iso_date()).unwrap();
        let date = |days: i64| {
            let ms = (today + days) * 86_400_000;
            chrono_date(ms)
        };
        assert_eq!(away(&date(-2), crate::services::now()), Some(Away::Out));
        assert_eq!(away(&date(4), crate::services::now()), Some(Away::Days(4)));
        assert_eq!(away(&date(20), crate::services::now()), Some(Away::Later));
        assert_eq!(away("soon", crate::services::now()), None);
    }

    /// Days since 1970 as an ISO date.
    fn chrono_date(ms: i64) -> String {
        let z = ms / 86_400_000 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let (day, month) = (
            doy - (153 * mp + 2) / 5 + 1,
            if mp < 10 { mp + 3 } else { mp - 9 },
        );
        let year = yoe + era * 400 + i64::from(month <= 2);
        format!("{year:04}-{month:02}-{day:02}")
    }

    #[test]
    fn a_premiere_wins_over_a_new_season_and_a_new_episode() {
        let mut item = nuvio_trackers::WatchProgressEntry::new("series", "tt1", "series", "ep1", "Series")
            .to_continue_watching_item();
        assert_eq!(Tone::of(&item), Tone::Plain);
        item.is_release_alert = true;
        assert_eq!(Tone::of(&item), Tone::Episode);
        item.is_new_season_release = true;
        assert_eq!(Tone::of(&item), Tone::Season);
        item.is_premiere = true;
        assert_eq!(Tone::of(&item), Tone::Premiere);
    }
}
