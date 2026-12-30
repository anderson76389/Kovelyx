//! What was measured: the statistics of the sources (`UsenetStatsPage.svelte`) and the last start
//! (`UsenetDiagnosticsPage.svelte`). Nothing in either names a release.
use super::parts::{column, small, stat};
use super::*;
use gpui::{AnyElement, rgba};
use nuvio_engines::usenet::{
    startup_report::{NzbLookup, NzbWrite, Prefetch},
    stats_models::{IndexerStatsUi, ProviderStatsUi, StatsBar, StatsContent, StatsPeriod},
};

/// Shown for a value that was not measured or does not apply.
const NOT_MEASURED: &str = "—";
pub(super) fn milliseconds(value: Option<f64>) -> String {
    let measured = value.filter(|value| value.is_finite() && *value >= 0.);
    measured.map_or(NOT_MEASURED.to_owned(), |value| format!("{value:.0} ms"))
}
fn count(value: Option<i64>) -> String {
    value.map_or(NOT_MEASURED.to_owned(), |value| value.to_string())
}
fn mebibytes(bytes: Option<f64>) -> String {
    let measured = bytes.filter(|bytes| bytes.is_finite() && *bytes >= 0.);
    measured.map_or(NOT_MEASURED.to_owned(), |bytes| {
        format!("{} MiB", decimal(bytes / 1_048_576., 1))
    })
}
/// `formatDecimal`: a half goes up, and no language's own separators are used.
pub(super) fn decimal(value: f64, places: usize) -> String {
    let factor = 10_f64.powi(places as i32);
    format!("{:.places$}", (value * factor + 0.5).floor() / factor)
}

const PERIODS: [(StatsPeriod, &str); 3] = [
    (StatsPeriod::Last7Days, "usenet_stats_period_7"),
    (StatsPeriod::Last30Days, "usenet_stats_period_30"),
    (StatsPeriod::AllTime, "usenet_stats_period_all"),
];
const CONTENTS: [(StatsContent, &str); 3] = [
    (StatsContent::All, "usenet_stats_content_all"),
    (StatsContent::Movies, "usenet_stats_content_movies"),
    (StatsContent::Shows, "usenet_stats_content_shows"),
];
fn name_of<T: PartialEq>(all: &[(T, &'static str)], now: &T) -> &'static str {
    all.iter().find(|(one, _)| one == now).map_or("", |(_, key)| key)
}

fn period(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let now = a
        .native_settings
        .usenet
        .counts
        .as_ref()
        .map(|counts| counts.period);
    let pick = |(period, key): (StatsPeriod, &str)| {
        Pick::new(say(cx, key), now == Some(period), move |v, cx| {
            v.filter_usenet(move |data| data.set_usenet_period(period), cx)
        })
    };
    controls::one_of(
        say(cx, "usenet_stats_period"),
        PERIODS.into_iter().map(pick).collect(),
    )
}
fn content(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let now = a
        .native_settings
        .usenet
        .counts
        .as_ref()
        .map(|counts| counts.content);
    let pick = |(content, key): (StatsContent, &str)| {
        Pick::new(say(cx, key), now == Some(content), move |v, cx| {
            v.filter_usenet(move |data| data.set_usenet_content(content), cx)
        })
    };
    controls::one_of(
        say(cx, "usenet_stats_content"),
        CONTENTS.into_iter().map(pick).collect(),
    )
}
fn reset(_: &Desktop, cx: &Context<Player>) -> Dialog {
    Dialog {
        title: say(cx, "usenet_stats_reset").into(),
        message: say(cx, "usenet_stats_reset_confirm").into(),
        buttons: vec![
            dialog::Button::plain(say(cx, "usenet_cancel"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
            dialog::Button::accent(say(cx, "usenet_stats_reset_action"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
                v.filter_usenet(Data::reset_usenet_counts, cx);
            }),
        ],
        ..Default::default()
    }
}
impl Player {
    /// Changes what is counted, and shows the counts then.
    fn filter_usenet(&mut self, change: impl FnOnce(&Data) + Send + 'static, cx: &mut Context<Self>) {
        let work = move |data: &Data| {
            change(data);
            data.usenet_counts().ok().flatten()
        };
        let show = |v: &mut Self, counts, _: &mut Context<Self>| {
            v.app().native_settings.usenet.counts = counts;
        };
        self.keep_usenet(work, show, cx);
    }
}

pub(super) fn statistics(p: Div, saved: &Saved, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(counts) = &a.native_settings.usenet.counts else {
        return p;
    };
    let filters = vec![
        Row::open(
            "usenet-period",
            say(cx, "usenet_stats_period"),
            say(cx, name_of(&PERIODS, &counts.period)),
            |v, cx| v.ask_setting(period, cx),
        ),
        Row::open(
            "usenet-content",
            say(cx, "usenet_stats_content"),
            say(cx, name_of(&CONTENTS, &counts.content)),
            |v, cx| v.ask_setting(content, cx),
        ),
    ];
    let mut p = p.child(titled(say(cx, "usenet_stats_filters")).child(card(filters, a, cx)));
    let (indexers, providers) = (&saved.sources.indexers, &saved.sources.providers);
    let note = |key: &str| small(say(cx, key), dialog::MUTED).into_any_element();
    if indexers.is_empty() && providers.is_empty() {
        return p.child(group(a).child(column().child(note("usenet_stats_no_sources"))));
    }
    for (key, bars) in [
        ("usenet_stats_played_chart", &counts.played),
        ("usenet_stats_grabs", &counts.grabs),
        ("usenet_stats_articles", &counts.articles),
    ] {
        if !bars.is_empty() {
            let bars = column().children(bars.iter().map(|bar| bar_row(bar, a)));
            p = p.child(titled(say(cx, key)).child(group(a).child(bars)));
        }
    }
    let lines = |lines: Option<Vec<Line>>| -> Vec<AnyElement> {
        let Some(lines) = lines else {
            return vec![note("usenet_stats_no_data")];
        };
        let line = |(key, value)| stat(say(cx, key), value, dialog::TEXT).into_any_element();
        lines.into_iter().map(line).collect()
    };
    let all_time = counts.period == StatsPeriod::AllTime;
    for one in indexers {
        let stats = counts.indexers.get(&one.id);
        let stats = lines(stats.and_then(|stats| indexer_lines(stats, all_time, cx)));
        p = p.child(titled(one.name.clone()).child(group(a).child(column().children(stats))));
    }
    for one in providers {
        let name = if one.name.trim().is_empty() {
            &one.host
        } else {
            &one.name
        };
        let stats = counts.providers.get(&one.id);
        let stats = lines(stats.and_then(|stats| provider_lines(stats, all_time, cx)));
        p = p.child(titled(name.clone()).child(group(a).child(column().children(stats))));
    }
    let again = Row::open(
        "usenet-reset",
        say(cx, "usenet_stats_reset"),
        say(cx, "usenet_stats_reset_desc"),
        |v, cx| v.ask_setting(reset, cx),
    );
    p.child(card(vec![again], a, cx))
}

/// `BarRow`.
fn bar_row(bar: &StatsBar, a: &Desktop) -> Div {
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let track = div()
        .flex_1()
        .h(px(10.))
        .overflow_hidden()
        .rounded(px(5.))
        .bg(rgba(dialog::MUTED << 8 | 64))
        .when(bar.fraction > 0., |s| {
            s.child(
                div()
                    .h_full()
                    .w(gpui::relative(bar.fraction))
                    .rounded(px(5.))
                    .bg(accent),
            )
        });
    words(12., 16.)
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .flex_none()
                .w(px(120.))
                .truncate()
                .text_color(rgb(dialog::MUTED))
                .child(bar.name.clone()),
        )
        .child(track)
        .child(
            div()
                .flex_none()
                .w(px(48.))
                .truncate()
                .text_align(gpui::TextAlign::Right)
                .child(bar.value.to_string()),
        )
}

type Line = (&'static str, String);
fn since(at: Option<i64>, all_time: bool, cx: &gpui::App) -> Option<Line> {
    let at = at.filter(|_| all_time)?;
    Some(("usenet_stats_since", moment_text(cx, at, Moment::Exact)))
}
fn indexer_lines(stats: &IndexerStatsUi, all_time: bool, cx: &gpui::App) -> Option<Vec<Line>> {
    let counts = stats.counts.as_ref()?;
    // Today's part, where there is one.
    let with_today = |all: i32, today: Option<i32>| match today.filter(|today| *today > 0) {
        Some(today) => fill(
            cx,
            "usenet_stats_with_today",
            &[Arg::Number(all), Arg::Number(today)],
        ),
        None => all.to_string(),
    };
    let today = stats.today.as_ref();
    let parts = [
        (counts.failed_searches, "usenet_stats_failed"),
        (counts.paused_searches, "usenet_stats_paused"),
    ];
    let parts: Vec<_> = parts
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, key)| fill(cx, key, &[Arg::Number(count)]))
        .collect();
    let mut lines = vec![(
        "usenet_stats_searches",
        if parts.is_empty() {
            counts.searches.to_string()
        } else {
            format!("{} ({})", counts.searches, parts.join(", "))
        },
    )];
    lines.extend(stats.search_yield.map(|found| {
        let form = if found.average_releases == 1 {
            "usenet_stats_releases_average.one"
        } else {
            "usenet_stats_releases_average.other"
        };
        let percent = format!("{}%", found.percent);
        let with = [Arg::Text(&percent), Arg::Number(found.average_releases)];
        ("usenet_stats_with_results", fill(cx, form, &with))
    }));
    let requests = with_today(counts.requests, today.map(|today| today.requests));
    lines.push(("usenet_stats_requests", requests));
    lines.extend(
        stats
            .average_response_ms
            .map(|ms| ("usenet_stats_response", in_ms(ms, cx))),
    );
    lines.push(("usenet_stats_limited", counts.limited_requests.to_string()));
    lines.push(("usenet_stats_failed_requests", counts.failed_requests.to_string()));
    let grabs = with_today(counts.grabs, today.map(|today| today.grabs));
    lines.push(("usenet_stats_grabs", grabs));
    lines.push((
        "usenet_stats_outcomes",
        format!("{} / {}", counts.played, counts.unavailable),
    ));
    lines.extend(since(stats.since, all_time, cx));
    Some(lines)
}
fn provider_lines(stats: &ProviderStatsUi, all_time: bool, cx: &gpui::App) -> Option<Vec<Line>> {
    let counts = stats.counts.as_ref()?;
    let mut lines = vec![("usenet_stats_articles", counts.articles.to_string())];
    lines.extend(stats.completion.map(|completion| {
        let part = format!("{}%", decimal(completion, 1));
        let with = [Arg::Text(&part), number(counts.missing)];
        (
            "usenet_stats_completion",
            fill(cx, "usenet_stats_completion_value", &with),
        )
    }));
    lines.push(("usenet_stats_errors", counts.errors.to_string()));
    let size = decimal(counts.bytes as f64 / f64::from(1 << 30), 2);
    lines.push((
        "usenet_stats_downloaded",
        fill(cx, "usenet_stats_gib", &[Arg::Text(&size)]),
    ));
    let first = stats.average_first_byte_ms;
    lines.extend(first.map(|ms| ("usenet_stats_first_byte", in_ms(ms, cx))));
    let sessions = if counts.failed_opens > 0 {
        let with = [Arg::Number(counts.sessions), Arg::Number(counts.failed_opens)];
        fill(cx, "usenet_stats_sessions_failed", &with)
    } else {
        counts.sessions.to_string()
    };
    lines.push(("usenet_stats_sessions", sessions));
    lines.extend(since(stats.since, all_time, cx));
    Some(lines)
}
fn number(value: i64) -> Arg<'static> {
    Arg::Number(i32::try_from(value).unwrap_or(i32::MAX))
}
fn in_ms(ms: i64, cx: &gpui::App) -> String {
    fill(cx, "usenet_stats_ms", &[number(ms)])
}

pub(super) fn diagnostics(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(last) = &a.native_settings.usenet.startup else {
        return p;
    };
    let part =
        |title: &str, lines: Vec<Div>| titled(say(cx, title)).child(group(a).child(column().children(lines)));
    let note = |key: &str| small(say(cx, key), dialog::MUTED);
    let Some(last) = last else {
        return p.child(part("usenet_last_startup", vec![note("usenet_diag_empty")]));
    };
    let line = |key: &str, value: String| stat(say(cx, key), value, dialog::TEXT);
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let on_off = |on: bool| say(cx, if on { "usenet_diag_on" } else { "usenet_diag_off" }).to_owned();
    let ms = |key: &str, value: Option<f64>| line(key, milliseconds(value));
    let when = last.recorded_at_ms.map(|at| moment_text(cx, at, Moment::Exact));
    let summary = vec![
        line(
            "usenet_diag_when",
            when.unwrap_or_else(|| NOT_MEASURED.to_owned()),
        ),
        line("usenet_fast_mkv", on_off(last.fast_mkv_startup)),
        line("usenet_fast_nzb", on_off(last.fast_nzb_fetch)),
        stat(say(cx, "usenet_diag_total"), milliseconds(last.total_ms), accent),
        ms("usenet_diag_boot", last.engine_boot_ms),
        line("usenet_diag_reused", on_off(last.engine_reused)),
        ms("usenet_diag_session", last.session_ms),
        ms("usenet_diag_handoff", last.handoff_ms),
        ms("usenet_diag_player", last.player_ms),
        ms("usenet_diag_decoder", last.decoder_setup_ms),
    ];
    let prefetch = match last.prefetch {
        Prefetch::SkippedFewConnections => "usenet_diag_limited_connections",
        Prefetch::HeadAndTailReady => "usenet_diag_head_tail_ready",
        Prefetch::Partial => "usenet_diag_prefetch_partial",
        Prefetch::Off => "usenet_diag_off",
        Prefetch::NotApplicable => "usenet_diag_not_applicable",
    };
    let engine = vec![
        line("usenet_diag_prefetch", say(cx, prefetch).to_owned()),
        ms("usenet_diag_nzb", last.nzb_load_ms),
        ms("usenet_diag_selection", last.selection_ms),
        ms("usenet_diag_archive", last.archive_discovery_ms),
        ms("usenet_diag_range_wait", last.longest_request_wait_ms),
        ms("usenet_diag_head_ready", last.head_ready_ms),
        ms("usenet_diag_tail_ready", last.tail_ready_ms),
        ms("usenet_diag_first_bytes", last.first_media_bytes_ms),
        note("usenet_diag_overlap"),
    ];
    let nzb = vec![
        ms("usenet_diag_provider_setup", last.provider_setup_ms),
        ms("usenet_diag_provider_first", last.first_nntp_metadata_ms),
        ms("usenet_diag_lookup_time", last.nzb_cache_lookup_ms),
        ms("usenet_diag_headers_time", last.nzb_headers_ms),
        ms("usenet_diag_body_time", last.nzb_body_read_ms),
        ms("usenet_diag_parse_time", last.nzb_parse_ms),
        ms("usenet_diag_index_time", last.nzb_index_ms),
        ms("usenet_diag_io_time", last.nzb_cache_io_ms),
        ms("usenet_diag_bind_time", last.nzb_cache_bind_ms),
        note("usenet_diag_nzb_notes"),
    ];
    let named = |key: Option<&str>| key.map_or(NOT_MEASURED, |key| say(cx, key)).to_owned();
    let cache = vec![
        line("usenet_diag_nzb_cache", named(last.nzb_lookup.map(lookup))),
        line("usenet_diag_nzb_write", named(last.nzb_write.map(write))),
        line(
            "usenet_diag_nzb_size",
            mebibytes(last.nzb_bytes.map(|bytes| bytes as f64)),
        ),
        line("usenet_diag_hits", count(last.article_cache_hits)),
        line("usenet_diag_joins", count(last.shared_downloads)),
        line("usenet_diag_downloads", count(last.article_downloads)),
        line("usenet_diag_cancelled", count(last.cancelled_downloads)),
        line("usenet_diag_memory", mebibytes(last.article_buffer_bytes)),
    ];
    p.child(part("usenet_last_startup", summary))
        .child(part("usenet_diag_engine", engine))
        .child(part("usenet_diag_nzb_stages", nzb))
        .child(part("usenet_diag_cache", cache))
}
fn lookup(found: NzbLookup) -> &'static str {
    match found {
        NzbLookup::Hit => "usenet_diag_nzb_hit",
        NzbLookup::Disabled => "usenet_diag_off",
        NzbLookup::Miss => "usenet_diag_nzb_miss",
        NzbLookup::Expired => "usenet_diag_nzb_expired",
        NzbLookup::Invalid => "usenet_diag_nzb_invalid",
        NzbLookup::DiskError => "usenet_diag_nzb_disk_error",
    }
}
fn write(done: NzbWrite) -> &'static str {
    match done {
        NzbWrite::Saved => "usenet_diag_nzb_saved",
        NzbWrite::Oversized => "usenet_diag_nzb_oversized",
        NzbWrite::Cancelled => "usenet_diag_nzb_cancelled",
        NzbWrite::Invalid => "usenet_diag_nzb_not_saved",
        NzbWrite::DiskError => "usenet_diag_nzb_disk_error",
        NzbWrite::Busy => "usenet_diag_nzb_busy",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_as_the_release_writes_them() {
        assert_eq!(milliseconds(Some(1234.4)), "1234 ms");
        assert_eq!(milliseconds(Some(-1.)), "—");
        assert_eq!(milliseconds(None), "—");
        assert_eq!(mebibytes(Some(1_572_864.)), "1.5 MiB");
        assert_eq!(decimal(99.95, 1), "100.0");
        assert_eq!(decimal(0.125, 2), "0.13");
        assert_eq!(decimal(12.5, 0), "13");
    }
}
