//! `DownloadsScreen`: what is downloading, the films and the series that are there, the page of a
//! series, and what can be done with one of them.
use super::sheet;
use crate::{
    desktop::{
        dialog,
        parts::{icon, press, words},
        scrollbar, shell, *,
    },
    locale::tr,
    locale_format::{Arg, plural, text},
    services::{downloads::Torrent, own_posters::Screen},
};
use gpui::{
    AnyElement, Div, FontWeight, PathBuilder, SharedString, Stateful, canvas, div, linear_color_stop,
    linear_gradient, point, prelude::*, px, rgb, rgba,
};
use nuvio_core::downloads::{DownloadItem, DownloadStatus, sorted_for_series_downloads};
use std::collections::{BTreeMap, HashMap, HashSet};

const DANGER: u32 = 0xe36a8a;
/// How large the picture of a row is at most.
const EDGE: u32 = 192;
const MOVE: Duration = Duration::from_millis(1_200);

fn joined(parts: impl IntoIterator<Item = Option<String>>) -> String {
    let parts = parts.into_iter().flatten();
    let parts: Vec<String> = parts.filter(|part| !part.is_empty()).collect();
    parts.join(" • ")
}
fn size(bytes: i64, cx: &gpui::App) -> String {
    super::cloud::size(bytes.max(0) as u64, cx)
}
fn together<'a>(items: impl IntoIterator<Item = &'a DownloadItem>, cx: &gpui::App) -> String {
    size(items.into_iter().map(DownloadItem::size_on_disk_bytes).sum(), cx)
}
fn episodes(count: usize, cx: &gpui::App) -> String {
    let keys = ["downloads_episodes.one", "downloads_episodes.other"];
    plural(cx, keys, ["%1$d episode", "%1$d episodes"], count as i32)
}
fn time_left(left_ms: i64, cx: &gpui::App) -> String {
    let left = (left_ms / 60_000).max(1) as i32;
    if left >= 60 {
        let parts = [Arg::Number(left / 60), Arg::Number(left % 60)];
        return text(
            cx,
            "home_continue_watching_hours_minutes_left",
            "%1$dh %2$dm left",
            &parts,
        );
    }
    let left = [Arg::Number(left)];
    text(cx, "home_continue_watching_minutes_left", "%1$dm left", &left)
}

/// `downloadEpisodeCode`.
fn code(item: &DownloadItem, cx: &gpui::App) -> Option<String> {
    let numbers = [item.season_number?, item.episode_number?].map(Arg::Number);
    Some(text(
        cx,
        "compose_player_episode_code_full",
        "S%1$d E%2$d",
        &numbers,
    ))
}
fn episode_name(item: &DownloadItem) -> Option<String> {
    let name = item.episode_title.as_deref()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}
/// `downloadEpisodeLabel`.
fn episode_label(item: &DownloadItem, cx: &gpui::App) -> Option<String> {
    Some(joined([Some(code(item, cx)?), episode_name(item)]))
}
/// `downloadEpisodeDisplayTitle`.
fn episode_title(item: &DownloadItem, cx: &gpui::App) -> String {
    let number = item.episode_number.map(|number| {
        let number = [Arg::Number(number)];
        text(cx, "compose_player_episode_code_episode_only", "E%1$d", &number)
    });
    Some(joined([number, episode_name(item)]))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| item.title.clone())
}

/// `downloadActiveStatusText`.
fn active_status(item: &DownloadItem, speed: Option<i64>, cx: &gpui::App) -> String {
    let total = item.total_bytes.filter(|total| *total > 0);
    let done = size(item.downloaded_bytes, cx);
    let done = match total {
        Some(total) => format!("{done} / {}", size(total, cx)),
        None => done,
    };
    let words = [Arg::Text(&done)];
    match item.status {
        DownloadStatus::Paused => return text(cx, "downloads_status_paused", "Paused • %1$s", &words),
        DownloadStatus::Failed => {
            let why = item.error_message.clone().filter(|why| !why.trim().is_empty());
            return why.unwrap_or_else(|| tr(cx, "downloads_status_failed", "Failed").into());
        }
        _ => {}
    }
    let share = format!("{}%", (item.progress_fraction() * 100.) as i32);
    let Some(speed) = speed else {
        return match total {
            Some(_) => joined([Some(share), Some(done)]),
            None => text(cx, "downloads_status_downloading", "Downloading • %1$s", &words),
        };
    };
    let pace = size(speed, cx);
    let pace = text(cx, "downloads_speed", "%1$s/s", &[Arg::Text(&pace)]);
    let Some(total) = total else {
        return joined([Some(done), Some(pace)]);
    };
    let left = (total - item.downloaded_bytes).max(0).saturating_mul(1_000) / speed;
    joined([Some(share), Some(pace), Some(time_left(left, cx))])
}

/// `downloadTorrentStatusText`.
fn torrent_status(torrent: Option<Torrent>, cx: &gpui::App) -> String {
    match torrent {
        Some(Torrent::Waiting) => tr(
            cx,
            "downloads_torrent_waiting",
            "Waiting for another download from this torrent",
        )
        .into(),
        Some(Torrent::From(who)) if who.peers > 0 => {
            crate::desktop::torrents::from_whom(who.seeds, who.peers, cx)
        }
        _ => tr(cx, "player_torrent_connecting_peers", "Connecting to peers…").into(),
    }
}

/// `downloadWatchStatusText`.
fn watch_status(item: &DownloadItem, a: &Desktop, cx: &gpui::App) -> Option<String> {
    let seen = a.download_queue.seen(item);
    if seen.watched {
        return Some(tr(cx, "episodes_cd_watched", "Watched").into());
    }
    if seen.left_ms > 0 {
        return Some(time_left(seen.left_ms, cx));
    }
    let share = format!("{}%", (seen.progress * 100.) as i32);
    let share = [Arg::Text(&share)];
    (seen.progress > 0.).then(|| text(cx, "home_continue_watching_watched", "%1$s watched", &share))
}

/// What is there: a film, or the episodes of a series.
enum Entry<'a> {
    Film(&'a DownloadItem),
    Series {
        episodes: Vec<DownloadItem>,
        downloading: usize,
    },
}
impl Entry<'_> {
    fn added(&self) -> i64 {
        match self {
            Self::Film(item) => item.created_at_epoch_ms,
            Self::Series { episodes, .. } => {
                let added = episodes.iter().map(|item| item.created_at_epoch_ms);
                added.max().unwrap_or_default()
            }
        }
    }
}

/// `downloadedEntries`, the newest first.
fn entries(items: &[DownloadItem]) -> Vec<Entry<'_>> {
    let mut series: HashMap<&str, (Vec<DownloadItem>, usize)> = HashMap::new();
    let mut entries = Vec::new();
    for item in items {
        let done = item.status == DownloadStatus::Completed;
        if item.is_episode() {
            let (episodes, downloading) = series.entry(&item.parent_meta_id).or_default();
            if done {
                episodes.push(item.clone());
            } else {
                *downloading += 1;
            }
        } else if done {
            entries.push(Entry::Film(item));
        }
    }
    for (mut episodes, downloading) in series.into_values().filter(|(episodes, _)| !episodes.is_empty()) {
        sorted_for_series_downloads(&mut episodes);
        entries.push(Entry::Series {
            episodes,
            downloading,
        });
    }
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.added()));
    entries
}

fn small(text: impl Into<SharedString>, color: u32) -> Div {
    let line = words(13., 18.).truncate().text_color(rgb(color));
    line.child(text.into())
}
fn name(text: impl Into<SharedString>) -> Div {
    words(16., 20.)
        .truncate()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(dialog::TEXT))
        .child(text.into())
}

/// The page draws with the theme's colours and the posters' corners.
struct View<'a, 'c> {
    a: &'a Desktop,
    cx: &'a Context<'c, Player>,
    radius: f32,
}
impl View<'_, '_> {
    fn picture(&self, url: Option<String>, width: f32, height: f32, without: AnyElement) -> Div {
        let frame = div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .overflow_hidden()
            .rounded(px(self.radius))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(shell::colors(self.a).background_card.to_rgb_u32()));
        let images = self.a.data.as_ref().and_then(|data| data.images.clone());
        match images.zip(url) {
            Some((images, url)) => {
                let picture = self.a.artwork.panel(images, url, EDGE, self.radius);
                frame.child(picture.size_full())
            }
            None => frame.child(without),
        }
    }
    /// `DownloadPoster`.
    fn poster(&self, item: &DownloadItem) -> Div {
        let title = words(16., 20.)
            .px(px(4.))
            .text_center()
            .line_clamp(3)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(dialog::MUTED))
            .child(item.title.clone());
        let own = self.a.data.as_ref().and_then(|data| {
            let (id, kind) = (&item.parent_meta_id, &item.parent_meta_type);
            data.own_posters.poster(id, kind, Screen::Library)
        });
        let own = own.filter(|url| self.a.artwork.variant_outcome(url, EDGE) != Some(false));
        let poster = own.or_else(|| item.poster_artwork());
        self.picture(poster, 48., 72., title.into_any_element())
    }
    /// `DownloadThumbnail`.
    fn thumbnail(&self, item: &DownloadItem, progress: f32) -> Div {
        let without = icon("material:movie", 20., dialog::MUTED).into_any_element();
        let accent = shell::colors(self.a).secondary.to_rgb_u32();
        let picture = self.picture(item.landscape_artwork(), 96., 54., without);
        picture.when(progress > 0., |picture| {
            let done = div().h_full().rounded_full().bg(rgb(accent));
            let bar = div()
                .absolute()
                .left(px(4.))
                .right(px(4.))
                .bottom(px(4.))
                .h(px(3.))
                .overflow_hidden()
                .rounded_full()
                .bg(rgba(0xffffff4d));
            picture.child(bar.child(done.w(gpui::relative(progress.min(1.)))))
        })
    }

    fn button(
        &self,
        id: String,
        label: String,
        content: impl IntoElement,
        run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
    ) -> Stateful<Div> {
        press(SharedString::from(id), label, self.cx, run)
            .flex_none()
            .size(px(48.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .hover(|button| button.bg(rgba(0xf5f7f814)))
            // What the row does is not meant too.
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(content)
    }
    fn more(&self, item: &DownloadItem) -> Stateful<Div> {
        let label = tr(self.cx, "details_actions_menu_label", "More actions");
        let id = item.id.clone();
        self.button(
            format!("download-more-{id}"),
            format!("{label}: {}", item.title),
            icon("material:moreVert", 24., 0xb9bec6),
            move |v, cx| v.open_download_actions(&id, cx),
        )
    }

    fn row(
        &self,
        id: String,
        label: String,
        picture: Div,
        lines: Div,
        end: impl IntoElement,
        run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
    ) -> Stateful<Div> {
        press(SharedString::from(id), label, self.cx, run)
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.))
            // The ring is around the row, which has no room of its own.
            .m(px(-2.))
            .rounded(px(self.radius + 2.))
            .child(picture)
            .child(lines.flex_1().min_w_0().flex().flex_col().gap(px(2.)))
            .child(end)
    }
    /// A row about one download, whose actions a long press and a right click open too.
    fn item_row(
        &self,
        item: &DownloadItem,
        picture: Div,
        lines: Div,
        end: impl IntoElement,
        run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
    ) -> Stateful<Div> {
        let id = item.id.clone();
        let label = joined([Some(item.title.clone()), episode_label(item, self.cx)]);
        let row = self.row(format!("download-{id}"), label, picture, lines, end, run);
        zoom_menu::held(row, move |v, _, cx| v.open_download_actions(&id, cx), self.cx)
    }

    /// `ActiveDownloadRow`.
    fn active(&self, item: &DownloadItem, of_series: bool) -> Stateful<Div> {
        let cx = self.cx;
        let failed = item.status == DownloadStatus::Failed;
        let torrent = self.a.download_queue.torrent(item);
        // It stands still for as long as the same torrent is being watched.
        let watched = torrent == Some(Torrent::Playing) && item.status == DownloadStatus::Downloading;
        let status = if watched {
            let still = DownloadItem {
                status: DownloadStatus::Paused,
                ..item.clone()
            };
            active_status(&still, None, cx)
        } else {
            active_status(item, self.a.download_queue.speed(item), cx)
        };
        let (title, label) = if of_series {
            (episode_title(item, cx), None)
        } else {
            (item.title.clone(), episode_label(item, cx))
        };
        let lines = div()
            .child(name(title))
            .children(label.map(|label| small(label, 0xb9bec6)))
            .child(small(status, if failed { DANGER } else { dialog::MUTED }))
            .when(
                item.torrent_source.is_some() && item.status == DownloadStatus::Downloading && !watched,
                |lines| {
                    let torrent = torrent_status(torrent, cx);
                    lines.child(small(torrent, dialog::MUTED))
                },
            );
        let (glyph, label) = turn(item.status, cx);
        let content = if failed {
            icon(glyph, 24., DANGER).into_any_element()
        } else {
            let inside = icon(glyph, 16., dialog::TEXT);
            self.ring(item).child(inside).into_any_element()
        };
        let (turned, opened) = (item.id.clone(), item.id.clone());
        let end = self.button(
            format!("download-turn-{}", item.id),
            format!("{label}: {}", item.title),
            content,
            move |v, cx| v.toggle_download(&turned, cx),
        );
        self.item_row(item, self.thumbnail(item, 0.), lines, end, move |v, cx| {
            v.open_download_actions(&opened, cx)
        })
    }

    /// How far a download is, around the icon that stops or starts it.
    fn ring(&self, item: &DownloadItem) -> Div {
        let downloading = item.status == DownloadStatus::Downloading;
        let share = item.has_known_size().then(|| item.progress_fraction());
        let colors = shell::colors(self.a);
        let stops: Vec<u32> = colors.accent_gradient.iter().map(|c| c.to_rgb_u32()).collect();
        let accent = colors.secondary.to_rgb_u32();
        let ends = match (stops.first(), stops.last()) {
            (Some(first), Some(last)) if downloading => (*first, *last),
            _ if downloading => (accent, accent),
            _ => (dialog::MUTED, dialog::MUTED),
        };
        let still = self.cx.reduce_motion();
        let turns = downloading && share.is_none();
        let circle = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let (from, sweep) = match share {
                    Some(share) => (0., share),
                    None if !turns => (0., 0.),
                    None if still => (0., 0.25),
                    None => {
                        window.request_animation_frame();
                        let whole = MOVE.as_millis() as i64;
                        ((services::now() % whole) as f32 / whole as f32, 0.25)
                    }
                };
                let radius = f32::from(bounds.size.width) / 2. - 1.;
                let at = |turn: f32| {
                    let (y, x) = ((turn - 0.25) * std::f32::consts::TAU).sin_cos();
                    bounds.center() + point(px(radius * x), px(radius * y))
                };
                let mut paint = |from: f32, sweep: f32, (first, last): (u32, u32)| {
                    // Half a turn at a time, because an arc does not end where it began.
                    let mut path = PathBuilder::stroke(px(2.));
                    path.move_to(at(from));
                    for part in [0.5, 1.] {
                        let to = at(from + sweep * part);
                        path.arc_to(point(px(radius), px(radius)), px(0.), false, true, to);
                    }
                    if let Ok(path) = path.build() {
                        let (first, last) = (
                            linear_color_stop(rgb(first), 0.),
                            linear_color_stop(rgb(last), 1.),
                        );
                        window.paint_path(path, linear_gradient(180., first, last));
                    }
                };
                paint(0., 1., (0x3a4040, 0x3a4040));
                if sweep > 0. {
                    paint(from, sweep, ends);
                }
            },
        );
        div()
            .relative()
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .child(circle.absolute().inset_0())
    }

    fn entry(&self, entry: &Entry<'_>) -> Stateful<Div> {
        let (a, cx) = (self.a, self.cx);
        match entry {
            Entry::Film(item) => {
                let about = joined([
                    Some(tr(cx, "media_movie", "Movie").to_owned()),
                    Some(size(item.size_on_disk_bytes(), cx)),
                ]);
                let lines = div()
                    .child(name(item.title.clone()))
                    .child(small(about, 0xb9bec6))
                    .children(watch_status(item, a, cx).map(|status| small(status, dialog::MUTED)));
                let id = item.id.clone();
                self.item_row(item, self.poster(item), lines, self.more(item), move |v, cx| {
                    v.play_download(id.clone(), cx)
                })
            }
            Entry::Series {
                episodes: parts,
                downloading,
            } => {
                let cover = &parts[0];
                let about = joined([
                    Some(tr(cx, "media_series", "Series").to_owned()),
                    Some(episodes(parts.len(), cx)),
                    Some(together(parts, cx)),
                ]);
                let more = (*downloading > 0).then(|| {
                    let count = [Arg::Number(*downloading as i32)];
                    text(cx, "downloads_downloading_count", "%1$d downloading", &count)
                });
                let lines = div()
                    .child(name(cover.title.clone()))
                    .child(small(about, 0xb9bec6))
                    .children(more.map(|more| small(more, dialog::MUTED)));
                let arrow = icon("material:keyboardArrowRight", 24., dialog::MUTED);
                let arrow = div().flex_none().px(px(12.)).child(arrow);
                let id = cover.parent_meta_id.clone();
                let key = format!("download-series-{id}");
                let label = cover.title.clone();
                self.row(key, label, self.poster(cover), lines, arrow, move |v, cx| {
                    v.show_downloads(Some(id.clone()), cx)
                })
            }
        }
    }

    fn episode(&self, item: &DownloadItem) -> Stateful<Div> {
        let (a, cx) = (self.a, self.cx);
        if item.status != DownloadStatus::Completed {
            return self.active(item, true);
        }
        let about = joined([
            Some(size(item.size_on_disk_bytes(), cx)),
            watch_status(item, a, cx),
        ]);
        let lines = div()
            .child(name(episode_title(item, cx)))
            .child(small(about, 0xb9bec6));
        let picture = self.thumbnail(item, a.download_queue.seen(item).progress);
        let id = item.id.clone();
        self.item_row(item, picture, lines, self.more(item), move |v, cx| {
            v.play_download(id.clone(), cx)
        })
    }

    fn section(&self, label: String, end: Option<AnyElement>) -> Div {
        let label = words(12., 14.)
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(dialog::MUTED))
            .child(label);
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .pt(px(8.))
            .child(label)
            .children(end)
    }
    fn summary(&self, about: String) -> Div {
        let line = words(14., 20.).flex_none().text_color(rgb(0xb9bec6));
        line.child(about)
    }

    fn all(&self, list: Div) -> Div {
        let (items, cx) = (&self.a.download_queue.items, self.cx);
        if items.is_empty() {
            let message = "Long-press a stream and choose Download file to watch it offline.";
            let message = tr(cx, "downloads_empty_message", message);
            return list.child(self.empty(Some(message)));
        }
        let titles: HashSet<&str> = items.iter().map(|item| item.parent_meta_id.as_str()).collect();
        let keys = ["downloads_titles.one", "downloads_titles.other"];
        let titles = plural(cx, keys, ["%1$d title", "%1$d titles"], titles.len() as i32);
        let summary = joined([Some(titles), Some(together(items, cx))]);
        let mut list = list.child(self.summary(summary));
        let active: Vec<&DownloadItem> = items
            .iter()
            .filter(|item| item.status != DownloadStatus::Completed)
            .collect();
        if !active.is_empty() {
            let has = |status| active.iter().any(|item| item.status == status);
            let every = match active.len() {
                0 | 1 => None,
                _ if has(DownloadStatus::Downloading) => Some(tr(cx, "downloads_pause_all", "Pause all")),
                _ if has(DownloadStatus::Paused) => Some(tr(cx, "downloads_resume_all", "Resume all")),
                _ => None,
            };
            let every = every.map(|every| {
                let accent = shell::colors(self.a).secondary.to_rgb_u32();
                press("downloads-all", every, cx, Player::toggle_all_downloads)
                    .rounded(px(6.))
                    .text_size(px(17.28))
                    .line_height(px(21.6))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(accent))
                    .child(every)
                    .into_any_element()
            });
            let label = tr(cx, "downloads_section_active", "Active");
            list = list.child(self.section(label.into(), every));
            list = list.children(active.into_iter().map(|item| self.active(item, false)));
        }
        let there = entries(items);
        if !there.is_empty() {
            let label = tr(cx, "downloads_section_downloaded", "Downloaded");
            list = list.child(self.section(label.into(), None));
            list = list.children(there.iter().map(|entry| self.entry(entry)));
        }
        list
    }

    fn series(&self, list: Div, id: &str) -> Div {
        let (a, cx) = (self.a, self.cx);
        let items = of_series(a, id);
        if items.is_empty() {
            return list.child(self.empty(None));
        }
        let watched = items.iter().filter(|item| a.download_queue.seen(item).watched);
        let watched = watched.count() as i32;
        let watched = (watched > 0).then(|| {
            let watched = [Arg::Number(watched)];
            text(cx, "downloads_watched_count", "%1$d watched", &watched)
        });
        let summary = [
            Some(episodes(items.len(), cx)),
            Some(together(&items, cx)),
            watched,
        ];
        let mut list = list.child(self.summary(joined(summary)));
        let mut seasons: BTreeMap<i32, Vec<&DownloadItem>> = BTreeMap::new();
        for item in &items {
            let season = item.season_number.unwrap_or_default();
            seasons.entry(season).or_default().push(item);
        }
        for (season, items) in seasons {
            let label = match season {
                0 => tr(cx, "episodes_specials", "Specials").to_owned(),
                _ => text(cx, "episodes_season", "Season %1$d", &[Arg::Number(season)]),
            };
            let about = joined([
                Some(episodes(items.len(), cx)),
                Some(together(items.iter().copied(), cx)),
            ]);
            let about = small(about, dialog::MUTED).into_any_element();
            list = list.child(self.section(label, Some(about)));
            list = list.children(items.into_iter().map(|item| self.episode(item)));
        }
        list
    }

    /// `DownloadsEmptyState`.
    fn empty(&self, message: Option<&'static str>) -> Div {
        let title = tr(self.cx, "downloads_empty_title", "No downloads yet");
        let circle = div()
            .size(px(64.))
            .mb(px(8.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(shell::colors(self.a).background_card.to_rgb_u32()))
            .child(icon("material:download", 32., dialog::MUTED));
        let message = message.map(|message| {
            let line = words(14., 20.).text_center().text_color(rgb(dialog::MUTED));
            line.child(message)
        });
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .px(px(24.))
            .py(px(64.))
            .child(circle)
            .child(name(title))
            .children(message)
    }
}

/// The downloads of a series, episode after episode.
fn of_series(a: &Desktop, id: &str) -> Vec<DownloadItem> {
    let items = a.download_queue.items.iter();
    let own = items.filter(|item| item.is_episode() && item.parent_meta_id == id);
    let mut own: Vec<DownloadItem> = own.cloned().collect();
    sorted_for_series_downloads(&mut own);
    own
}

/// The icon and the name of what the button of a download that is not there yet does.
fn turn(status: DownloadStatus, cx: &gpui::App) -> (&'static str, &'static str) {
    match status {
        DownloadStatus::Downloading => ("material:pause", tr(cx, "compose_action_pause", "Pause")),
        DownloadStatus::Failed => ("material:refresh", tr(cx, "action_retry", "Retry")),
        _ => ("material:download", tr(cx, "action_resume", "Resume")),
    }
}

pub(super) fn view(series: Option<&str>, a: &Desktop, window: &gpui::Window, cx: &Context<Player>) -> Div {
    let radius = a.data.as_ref().map_or(12, |data| data.poster.corner_radius_dp);
    let radius = radius.clamp(0, 32) as f32;
    let page = View { a, cx, radius };
    let list = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .px(px(16.))
        .pt(px(4.))
        .pb(px(18.));
    let (title, list) = match series {
        None => {
            let title = tr(cx, "compose_settings_root_downloads_title", "Downloads");
            let shown = if a.download_queue.loaded {
                page.all(list)
            } else {
                list
            };
            (title.to_owned(), shown)
        }
        Some(id) => {
            let title = of_series(a, id).first().map(|item| item.title.clone());
            let without = || tr(cx, "downloads_show_downloads", "Show Downloads").into();
            (title.unwrap_or_else(without), page.series(list, id))
        }
    };
    let folder = tr(cx, "downloads_open_directory", "Open downloads folder");
    let folder = page.button(
        "downloads-folder".into(),
        folder.into(),
        icon("material:folder", 24., dialog::TEXT),
        Player::open_download_folder,
    );
    let scroll = &a.page_scroll;
    let list = div()
        .id("downloads-page")
        .size_full()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .child(list);
    let bar = scrollbar::vertical("downloads-bar", scroll, scrollbar::Tone::themed(a));
    let body = div().relative().flex_1().min_h_0().w_full();
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(super::screen_header(title, Some(folder), a, window, cx))
        .child(body.child(list).child(bar))
}

/// `DownloadActionSheet`, or the question before a download is deleted.
pub(in crate::desktop) fn overlay(
    a: &Desktop,
    height: f32,
    window: &gpui::Window,
    cx: &Context<Player>,
) -> Option<Stateful<Div>> {
    let queue = &a.download_queue;
    if let Some((id, focus)) = &queue.deleting {
        return Some(question(queue.item(id)?, focus, a, window, cx));
    }
    let (id, focus) = queue.actions.as_ref()?;
    let item = queue.item(id)?;
    let seen = queue.seen(item);
    let page = View {
        a,
        cx,
        radius: a
            .data
            .as_ref()
            .map_or(12, |data| data.poster.corner_radius_dp)
            .clamp(0, 32) as f32,
    };
    let bytes = item.size_on_disk_bytes();
    let about = joined([
        (bytes > 0).then(|| size(bytes, cx)),
        Some(item.provider_name.trim().to_owned()),
    ]);
    let title = words(18., 24.)
        .line_clamp(2)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(dialog::TEXT))
        .child(item.title.clone());
    let label = episode_label(item, cx).map(|label| {
        let line = words(14., 20.).truncate().text_color(rgb(0xb9bec6));
        line.child(label)
    });
    let copy = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(title)
        .children(label)
        .child(small(about, dialog::MUTED));
    let head = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(14.))
        .px(px(16.))
        .pt(px(2.))
        .pb(px(14.))
        .child(page.poster(item))
        .child(copy);
    let id = item.id.clone();
    let first = if item.status == DownloadStatus::Completed {
        let label = if seen.progress > 0. {
            tr(cx, "action_resume", "Resume")
        } else {
            tr(cx, "action_play", "Play")
        };
        action("play", "material:play", label, a, cx, move |v, cx| {
            v.close_download_actions(cx);
            v.play_download(id.clone(), cx);
        })
    } else {
        let (glyph, label) = turn(item.status, cx);
        action("turn", glyph, label, a, cx, move |v, cx| {
            v.close_download_actions(cx);
            v.toggle_download(&id, cx);
        })
    };
    let (kind, parent) = (item.parent_meta_type.clone(), item.parent_meta_id.clone());
    let label = tr(cx, "cw_action_go_to_details", "Go to details");
    let details = action("details", "material:info", label, a, cx, move |v, cx| {
        v.close_download_actions(cx);
        v.open_details(kind.clone(), parent.clone(), cx);
    });
    let id = item.id.clone();
    let label = tr(cx, "action_delete", "Delete");
    let delete = action("delete", "material:deleteOutline", label, a, cx, move |v, cx| {
        v.ask_to_delete_download(&id, cx)
    });
    let line = div().flex_none().h(px(1.)).mx(px(16.)).bg(rgba(0xffffff1a));
    let content = div()
        .flex()
        .flex_col()
        .pb(px(16.))
        .track_focus(focus)
        .tab_group()
        .child(head)
        .child(line)
        .child(first)
        .child(details)
        .child(delete);
    let close = Player::close_download_actions;
    let label = item.title.clone();
    Some(sheet::sheet(
        "download-actions",
        label,
        height,
        close,
        content,
        a,
        cx,
    ))
}

/// `NuvioBottomSheetActionRow`.
fn action(
    id: &'static str,
    glyph: &'static str,
    label: &'static str,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Stateful<Div> {
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let glyph = div()
        .flex_none()
        .size(px(36.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(12.))
        .bg(rgba(accent << 8 | 0x26))
        .child(icon(glyph, 24., accent));
    press(id, label, cx, run)
        .flex_none()
        .mx(px(8.))
        .min_h(px(56.))
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(14.))
        .rounded(px(12.))
        .hover(|row| row.bg(rgba(0xf5f7f814)))
        .child(glyph)
        .child(
            words(16., 24.)
                .truncate()
                .text_color(rgb(dialog::TEXT))
                .child(label),
        )
}

fn question(
    item: &DownloadItem,
    focus: &gpui::FocusHandle,
    a: &Desktop,
    window: &gpui::Window,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let called = match code(item, cx) {
        Some(code) => format!("{} {code}", item.title),
        None => item.title.clone(),
    };
    let title = text(
        cx,
        "downloads_delete_title",
        "Delete %1$s?",
        &[Arg::Text(&called)],
    );
    let bytes = item.size_on_disk_bytes();
    let message = if bytes > 0 {
        let bytes = size(bytes, cx);
        let words = [Arg::Text(&bytes)];
        text(
            cx,
            "downloads_delete_message",
            "This frees %1$s on this device.",
            &words,
        )
    } else {
        let message = "Are you sure you want to delete it?";
        tr(cx, "action_delete_confirm_message", message).into()
    };
    let close = |v: &mut Player, window: &mut gpui::Window, cx: &mut Context<Player>| {
        v.dismiss_download_modal(window, cx);
    };
    let id = item.id.clone();
    let delete = move |v: &mut Player, window: &mut gpui::Window, cx: &mut Context<Player>| {
        v.dismiss_download_modal(window, cx);
        v.delete_download(id.clone(), cx);
    };
    let panel = dialog::Panel {
        id: "download-delete",
        title: title.into(),
        text: Some(message.into_any_element()),
        body: None,
        buttons: vec![
            dialog::Button::plain(tr(cx, "action_cancel", "Cancel"), close),
            dialog::Button::danger(tr(cx, "action_delete", "Delete"), delete),
        ],
    };
    dialog::panel(panel, focus, close, a, window, cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, parent: &str, episode: Option<(i32, i32)>, done: bool, at: i64) -> DownloadItem {
        DownloadItem {
            id: id.into(),
            parent_meta_id: parent.into(),
            season_number: episode.map(|(season, _)| season),
            episode_number: episode.map(|(_, number)| number),
            created_at_epoch_ms: at,
            status: if done {
                DownloadStatus::Completed
            } else {
                DownloadStatus::Paused
            },
            ..Default::default()
        }
    }

    #[test]
    fn films_and_series_stand_by_when_they_were_added() {
        let items = [
            item("s2e1", "show", Some((2, 1)), true, 5),
            item("film", "film", None, true, 4),
            item("s1e2", "show", Some((1, 2)), true, 1),
            item("s1e1", "show", Some((1, 1)), false, 9),
            item("waiting", "other", Some((1, 1)), false, 9),
            item("coming", "coming", None, false, 9),
        ];
        let entries = entries(&items);
        assert_eq!(entries.len(), 2);
        let Entry::Series {
            episodes,
            downloading,
        } = &entries[0]
        else {
            panic!("the series was added last");
        };
        let ids: Vec<&str> = episodes.iter().map(|item| item.id.as_str()).collect();
        assert_eq!((ids, *downloading), (vec!["s1e2", "s2e1"], 1));
        assert!(matches!(entries[1], Entry::Film(film) if film.id == "film"));
    }

    #[test]
    fn a_line_leaves_out_what_is_not_known() {
        let line = joined([
            Some("S1 E2".into()),
            None,
            Some(String::new()),
            Some("Name".into()),
        ]);
        assert_eq!(line, "S1 E2 • Name");
    }
}
