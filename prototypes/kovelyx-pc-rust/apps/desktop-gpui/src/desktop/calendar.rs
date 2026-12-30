//! The episodes of the followed series by day (`CalendarScreen`): a month with one day beside it,
//! or the days one after the other. The dates are read in the background once the page is open and
//! whenever other series are followed.
use super::{
    home_scroll::{HomeScroll, ShelfKey},
    library::saved::{icon, icon_button},
    *,
};
use crate::{
    locale::tr,
    locale_format::{Arg, Skeleton, date_text, first_weekday, plural, text},
    services::{calendar::CalendarData, sync::Pulled, tracking::Event},
};
use gpui::{
    Div, FontWeight, Role, SharedString, Stateful, UniformListScrollHandle, Window, div, linear_color_stop,
    linear_gradient, prelude::*, px, rgb, rgba, uniform_list,
};
use nuvio_trackers::calendar::{
    self as core, CalendarEntry, CalendarMonth, CalendarUiState, CalendarViewMode as Mode,
};

/// A library or a history that changes brings more than one change.
const SETTLED: Duration = Duration::from_millis(500);
const PAD: f32 = 16.;
const GAP: f32 = 4.;
/// The day beside the month, and the room between them.
const DAY_PANE: f32 = 320.;
const PANE_GAP: f32 = 20.;
/// The date before the cards of an agenda.
const DATE: f32 = 64.;
const THUMBNAIL: f32 = 104.;
const PREMIERE: u32 = 0x7c3aed;
const NEW_SEASON: u32 = 0xb45309;

#[derive(Default)]
pub(super) struct Screen {
    data: Option<CalendarData>,
    /// Which series the dates were read for last.
    followed: Option<String>,
    month: Option<CalendarMonth>,
    day: Option<i64>,
    agenda: UniformListScrollHandle,
    /// The agenda was scrolled to the day it begins with.
    placed: bool,
    shelves: HomeScroll,
    day_scroll: gpui::ScrollHandle,
    checks: u64,
    premieres: Premieres,
}
/// The saved series that Home looks after, whose first episode may be near.
#[derive(Default)]
struct Premieres {
    checks: u64,
    asked: Vec<String>,
}

fn here(page: &Page) -> bool {
    matches!(page, Page::Calendar)
}

impl Player {
    pub(super) fn open_calendar(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        if a.data.is_none() {
            return;
        }
        a.calendar = Screen {
            premieres: std::mem::take(&mut a.calendar.premieres),
            ..Screen::default()
        };
        a.navigate(Page::Calendar, true);
        self.read_calendar(cx);
        cx.notify();
    }

    /// Shows the known dates, and asks for new ones when they are about other series than before.
    pub(super) fn read_calendar(&mut self, cx: &mut Context<Self>) {
        self.read_for_page(here, Data::native_calendar, Self::show_calendar, cx);
    }

    fn show_calendar(&mut self, data: CalendarData, cx: &mut Context<Self>) {
        let a = self.app();
        let screen = &mut a.calendar;
        let known = screen.followed.as_ref() == Some(&data.followed);
        screen.followed = Some(data.followed.clone());
        screen
            .month
            .get_or_insert_with(|| CalendarMonth::of(data.state.today));
        screen.data = Some(data);
        if !known && let Some(data) = a.data.clone() {
            rt().spawn(async move { data.tracking().refresh_schedule(None) });
        }
        cx.notify();
    }

    /// Other titles may be followed now.
    pub(super) fn check_calendar(&mut self, cx: &mut Context<Self>) {
        self.app().calendar.checks += 1;
        let check = self.app().calendar.checks;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLED).await;
            let _ = this.update(cx, |v, cx| {
                let last = v
                    .desktop
                    .as_ref()
                    .is_some_and(|a| here(&a.page) && a.calendar.checks == check);
                if last {
                    v.read_calendar(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn calendar_news(&mut self, news: &[Event], changed: Pulled, cx: &mut Context<Self>) {
        let mut done = news.iter().filter_map(|event| match event {
            Event::Calendar(done) => Some(*done),
            _ => None,
        });
        let Some(first) = done.next() else { return };
        let done = first || done.any(|done| done);
        match self.app().page {
            Page::Calendar => self.read_calendar(cx),
            // Next Up lists the premieres among them.
            Page::Section(Section::Home) if done && !changed.progress => self.refresh_home(false, cx),
            _ => {}
        }
    }

    /// `checkPremieres`: Home keeps the dates of the saved series that have not begun.
    pub(super) fn check_premieres(&mut self, wait: Duration, cx: &mut Context<Self>) {
        let premieres = &mut self.app().calendar.premieres;
        premieres.checks += 1;
        let check = premieres.checks;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let data = this.update(cx, |v, _| {
                let a = v.desktop.as_ref()?;
                let last = a.calendar.premieres.checks == check;
                let home = matches!(a.page, Page::Section(Section::Home));
                a.data.clone().filter(|_| last && home)
            });
            let Ok(Some(data)) = data else { return };
            let asked = data.clone();
            let due = rt().spawn(async move { asked.tracking().due_premieres() });
            let Ok(due) = due.await else { return };
            let _ = this.update(cx, |v, _| {
                let Some(a) = v.desktop.as_mut() else { return };
                let premieres = &mut a.calendar.premieres;
                if premieres.checks != check || premieres.asked == due {
                    return;
                }
                premieres.asked = due.clone();
                if !due.is_empty() {
                    rt().spawn(async move { data.tracking().refresh_schedule(Some(due)) });
                }
            });
        })
        .detach();
    }

    fn set_calendar_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let a = self.app();
        a.calendar.placed = false;
        if let Some(data) = &mut a.calendar.data {
            data.mode = mode;
        }
        if let Some(data) = a.data.clone() {
            rt().spawn(async move { data.tracking().set_calendar_mode(mode) });
        }
        cx.notify();
    }


    fn select_calendar_day(&mut self, day: i64, cx: &mut Context<Self>) {
        let screen = &mut self.app().calendar;
        screen.day = Some(day);
        screen.month = Some(CalendarMonth::of(day));
        screen.day_scroll.set_offset(Default::default());
        cx.notify();
    }

    fn open_calendar_entry(&mut self, entry: &CalendarEntry, cx: &mut Context<Self>) {
        self.open_details(entry.content_type.clone(), entry.content_id.clone(), cx)
    }
}

fn words(size: f32, line: f32) -> Div {
    div().lines(size * 1.08, line * 1.08)
}
/// labelMedium.
fn small() -> Div {
    words(12., 15.).font_weight(FontWeight::SEMIBOLD)
}

/// What the page shows, and which day and month are chosen.
struct View<'a, 'c> {
    state: &'a CalendarUiState,
    month: CalendarMonth,
    day: i64,
    a: &'a Desktop,
    cx: &'a Context<'c, Player>,
}

/// `CalendarEntry.artworkUrl`, and whether it would tell what happens in an episode that was not
/// watched yet.
fn artwork<'a>(entry: &'a CalendarEntry, state: &CalendarUiState) -> (Option<&'a str>, bool) {
    let (own, wide, poster) = (
        entry.episode.thumbnail.as_deref(),
        entry.background.as_deref(),
        entry.poster.as_deref(),
    );
    let url = if state.use_episode_thumbnails {
        own.or(wide).or(poster)
    } else {
        wide.or(poster).or(own)
    };
    let hides = state.blur_unwatched_episodes && !state.watched_keys.contains(&entry.key);
    (
        url,
        hides && url.is_some() && url == own && own != wide && own != poster,
    )
}

fn picture(a: &Desktop, art: (Option<&str>, bool), radius: f32) -> Option<gpui::Canvas<()>> {
    let (url, blurred) = art;
    let cache = a.data.as_ref()?.images.clone()?;
    let url = url?.to_owned();
    Some(if blurred {
        a.artwork.spoiler_panel(cache, url, 384, radius)
    } else {
        a.artwork.panel(cache, url, 384, radius)
    })
}

/// `EpisodeStatus`: the label, its ground and its colour.
fn status(
    entry: &CalendarEntry,
    says_aired: bool,
    ground: u32,
    cx: &Context<Player>,
) -> Option<(String, Option<u32>, u32)> {
    let aired = entry.released_at <= services::now();
    let soon = || {
        super::continue_watching::air_date(&entry.episode.released, false, cx)
            .unwrap_or_else(|| tr(cx, "calendar_upcoming", "Upcoming").into())
    };
    let first = entry.episode.episode == 1;
    if first && entry.episode.season == 1 {
        let premiere = tr(cx, "calendar_premiere", "Premiere");
        Some((premiere.into(), Some(PREMIERE), 0xffffff))
    } else if first {
        let label = if aired {
            tr(cx, "cw_new_season", "New Season").into()
        } else {
            soon()
        };
        Some((label, Some(NEW_SEASON), 0xffffff))
    } else if !aired {
        Some((soon(), Some(ground), dialog::TEXT))
    } else {
        says_aired.then(|| (tr(cx, "calendar_aired", "Aired").into(), None, dialog::MUTED))
    }
}

impl View<'_, '_> {
    fn ground(&self) -> u32 {
        shell::colors(self.a).background_card.to_rgb_u32()
    }
    fn accent(&self) -> u32 {
        shell::colors(self.a).secondary.to_rgb_u32()
    }
    fn date(&self, day: i64, skeleton: Skeleton) -> String {
        date_text(self.cx, day, skeleton)
    }

    fn button(
        &self,
        id: String,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
    ) -> Stateful<Div> {
        let clicked = run.clone();
        let button = div()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .aria_label(label)
            .cursor_pointer()
            .on_click(self.cx.listener(move |v, _, _, cx| clicked(v, cx)));
        spatial::target(button, id, self.a, self.cx, run)
    }
    fn entry_button(&self, entry: &CalendarEntry) -> Stateful<Div> {
        let open = Arc::new(entry.clone());
        let label = format!("{} · {}", entry.name, self.code(entry));
        let id = format!("calendar-entry-{}", entry.key);
        self.button(id, label, move |v, cx| v.open_calendar_entry(&open, cx))
    }

    fn code(&self, entry: &CalendarEntry) -> String {
        let numbers = [entry.episode.season, entry.episode.episode].map(Arg::Number);
        text(self.cx, "compose_player_episode_code", "S%1$dE%2$d", &numbers)
    }

    fn badge(&self, entry: &CalendarEntry, says_aired: bool) -> Option<Div> {
        let (label, ground, ink) = status(entry, says_aired, self.ground(), self.cx)?;
        let badge = small()
            .max_w_full()
            .truncate()
            .around(2.)
            .rounded(px(6.))
            .text_color(rgb(ink))
            .child(label);
        Some(match ground {
            Some(ground) => badge.px(px(6.)).bg(rgb(ground)),
            None => badge,
        })
    }

    /// `CalendarEpisodeRow`.
    fn row(&self, entry: &CalendarEntry) -> Stateful<Div> {
        let title = entry.episode.title.as_deref().map(str::trim);
        let line = match title.filter(|title| !title.is_empty()) {
            Some(title) => format!("{} · {title}", self.code(entry)),
            None => self.code(entry),
        };
        let art = picture(self.a, artwork(entry, self.state), 10.);
        let art = div()
            .relative()
            .flex_none()
            .w(px(THUMBNAIL))
            .h(px(THUMBNAIL * 9. / 16.))
            .rounded(px(10.))
            .bg(rgb(self.ground()))
            .children(art.map(|art| art.size_full()));
        let copy = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(3.))
            .child(
                words(16., 20.)
                    .max_w_full()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(dialog::TEXT))
                    .child(entry.name.clone()),
            )
            .child(
                words(14., 20.)
                    .max_w_full()
                    .line_clamp(2)
                    .text_color(rgb(dialog::TEXT_SECONDARY))
                    .child(line),
            )
            .children(self.badge(entry, true));
        self.entry_button(entry)
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .py(px(4.))
            .rounded(px(12.))
            .hover(|row| row.bg(rgba(0xf5f7f80f)))
            .child(art)
            .child(copy)
    }

    /// `CalendarEpisodeCard`.
    fn card(&self, entry: &CalendarEntry, width: f32, height: f32) -> Div {
        let a = self.a;
        let key = format!("calendar-card-{}", entry.key);
        let radius = a.data.as_ref().map_or(12, |d| d.poster.corner_radius_dp);
        let radius = radius.clamp(0, 32) as f32;
        let (grown, growing) = a.hovers.share(&key, self.cx);
        let more = |edge: f32| px(-edge * poster_card::GROWTH * grown / 2.);
        let back = shell::colors(a).background.to_rgb_u32();
        let title = entry.episode.title.as_deref().map(str::trim);
        let title = title.filter(|title| !title.is_empty()).map(|title| {
            words(12., 16.)
                .truncate()
                .text_color(rgb(dialog::TEXT_SECONDARY))
                .child(title.to_owned())
        });
        let copy = div()
            .absolute()
            .left(px(10.))
            .right(px(10.))
            .bottom(px(10.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_color(rgb(dialog::TEXT))
            .child(small().child(self.code(entry)))
            .child(
                words(14., 20.)
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(entry.name.clone()),
            )
            .children(title);
        let depth = a
            .data
            .as_ref()
            .is_some_and(|d| d.card_depth.episode_cards_enabled);
        let art = picture(a, artwork(entry, self.state), radius);
        let tile = self
            .entry_button(entry)
            .absolute()
            .left(more(width))
            .right(more(width))
            .top(more(height))
            .bottom(more(height))
            .rounded(px(radius))
            .bg(rgb(self.ground()))
            .children(art.map(|art| art.absolute().inset_0().size_full()))
            .child(shade::down(back, &[(0.45, 0.), (0.78, 0.7), (1., 0.95)], radius))
            .children(poster_card::depth(a, radius, depth))
            .child(copy)
            .children(
                self.badge(entry, false)
                    .map(|badge| badge.absolute().top(px(7.)).right(px(7.))),
            );
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .children(motion::next_frame(growing))
            .child(
                div()
                    .id(SharedString::from(format!("{key}-frame")))
                    .absolute()
                    .inset_0()
                    .on_hover(self.cx.listener(move |v, over: &bool, _, cx| {
                        v.app().hovers.enter(&key, *over);
                        cx.notify();
                    }))
                    .child(tile),
            )
    }

    /// `DateBadge`.
    fn date_badge(&self, day: i64) -> Div {
        let today = day == self.state.today;
        let ink = |plain: u32| rgb(if today { self.accent() } else { plain });
        let weekday = if today {
            tr(self.cx, "calendar_today", "Today").to_owned()
        } else {
            self.date(day, Skeleton::Weekday)
        };
        let number = core::iso_date_from_epoch_day(day);
        let number = number.rsplit('-').next().unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .items_center()
            .when(day < self.state.today, |badge| badge.opacity(0.55))
            .child(
                small()
                    .max_w_full()
                    .truncate()
                    .text_color(ink(dialog::MUTED))
                    .child(weekday.to_uppercase()),
            )
            .child(
                words(26., 30.)
                    .font_weight(FontWeight::BOLD)
                    .text_color(ink(dialog::TEXT))
                    .child(number.trim_start_matches('0').to_owned()),
            )
            .child(
                small()
                    .max_w_full()
                    .truncate()
                    .text_color(rgb(dialog::MUTED))
                    .child(self.date(day, Skeleton::Month).to_uppercase()),
            )
    }

    /// `NuvioChip`.
    fn chip(&self, id: &str, label: String, day: i64) -> Div {
        let chip = self
            .button(id.into(), label.clone(), move |v, cx| {
                v.select_calendar_day(day, cx)
            })
            .px(px(11.))
            .py(px(7.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(0x3a4040))
            .hover(|chip| chip.bg(rgba(0xf5f7f814)))
            .one_line(15.12, 19.44)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(dialog::MUTED))
            .child(label);
        div().flex_none().h(px(48.)).flex().items_center().child(chip)
    }

    /// `MonthNavigation`.
    fn navigation(&self) -> Div {
        let (state, month, cx) = (self.state, self.month, self.cx);
        let today = state.today;
        let step = |by: i32, enabled: bool| {
            let (id, label, path) = if by < 0 {
                let label = tr(cx, "calendar_previous_month", "Previous month");
                ("calendar-previous", label, "material:chevronLeft")
            } else {
                let label = tr(cx, "calendar_next_month", "Next month");
                ("calendar-next", label, "material:chevronRight")
            };
            if !enabled {
                return div()
                    .flex_none()
                    .size(px(48.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.4)
                    .child(icon(path, dialog::MUTED))
                    .into_any_element();
            }
            let to = month.plus(by);
            let day = if to == CalendarMonth::of(today) {
                today
            } else {
                to.first_day()
            };
            let run = move |v: &mut Player, cx: &mut Context<Player>| v.select_calendar_day(day, cx);
            icon_button(id, label, icon(path, dialog::TEXT), self.a, cx, run).into_any_element()
        };
        let title = self.date(month.first_day(), Skeleton::MonthOfYear);
        let away = self.day != today;
        let now = away.then(|| {
            let label = tr(cx, "calendar_today", "Today").to_owned();
            self.chip("calendar-today", label, today)
        });
        div()
            .flex()
            .items_center()
            .gap(px(GAP))
            .w_full()
            .min_w_0()
            .child(
                words(18., 24.)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(dialog::TEXT))
                    .child(title),
            )
            .children(now)
            .child(step(-1, month > state.first_month))
            .child(step(1, month < state.last_month))
    }

    /// `MonthGrid`, in the room it gets. A cell is `tall` where the page scrolls.
    fn grid(&self, wide: bool, tall: Option<f32>) -> Div {
        let first = first_weekday(self.cx);
        let cells = core::build_month_grid(self.month, first, self.state.today, &self.state.days_by_date);
        let weekdays = (0..7).map(|offset| {
            // Day 4 of the epoch was a Monday.
            let day = 3 + i64::from((first - 1 + offset) % 7 + 1);
            small()
                .flex_1()
                .min_w_0()
                .text_center()
                .whitespace_nowrap()
                .text_color(rgb(dialog::MUTED))
                .child(self.date(day, Skeleton::Weekday))
        });
        let weeks = cells
            .chunks(7)
            .filter(|week| week.iter().any(|cell| cell.in_month));
        let weeks = weeks.map(|week| {
            let line = div().flex().gap(px(GAP)).min_h_0();
            let line = match tall {
                Some(tall) => line.flex_none().h(px(tall)),
                None => line.flex_1(),
            };
            line.children(week.iter().map(|cell| self.cell(cell, wide)))
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(GAP))
            .child(div().flex().flex_none().gap(px(GAP)).children(weekdays))
            .children(weeks)
    }

    fn cell(&self, cell: &core::CalendarMonthCell, wide: bool) -> Stateful<Div> {
        const RADIUS: f32 = 10.;
        let day = cell.epoch_day;
        let month = CalendarMonth::of(day);
        let known = month >= self.state.first_month && month <= self.state.last_month;
        let choose = move |v: &mut Player, cx: &mut Context<Player>| {
            if known {
                v.select_calendar_day(day, cx)
            }
        };
        let (background, poster) = (cell.background.as_deref(), cell.poster.as_deref());
        let art = if wide {
            background.or(poster)
        } else {
            poster.or(background)
        };
        let art = picture(self.a, (art, false), RADIUS);
        let shade = art.is_some().then(|| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .h(gpui::relative(0.55))
                .rounded_t(px(RADIUS))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(rgba(0x000000a6), 0.),
                    linear_color_stop(rgba(0), 1.),
                ))
        });
        let art = art.map(|art| {
            let art = art.absolute().inset_0().size_full();
            let faint = if cell.in_month { 1. } else { 0.35 };
            div().absolute().inset_0().opacity(faint).child(art)
        });
        let palette = shell::colors(self.a);
        let number = small().absolute().top(px(4.)).left(px(4.));
        let number = if cell.is_today {
            number
                .px(px(5.))
                .rounded_full()
                .bg(rgb(self.accent()))
                .text_color(rgb(palette.on_secondary.to_rgb_u32()))
                .font_weight(FontWeight::BOLD)
        } else {
            let ink = if cell.in_month {
                dialog::TEXT
            } else {
                dialog::MUTED
            };
            number.px(px(2.)).text_color(rgb(ink))
        };
        let more = (cell.overflow > 0).then(|| {
            small()
                .around(0.)
                .absolute()
                .right(px(3.))
                .bottom(px(3.))
                .px(px(4.))
                .rounded(px(6.))
                .bg(rgba(0x000000a6))
                .text_color(rgb(0xffffff))
                .child(format!("+{}", cell.overflow))
        });
        let chosen = (day == self.day).then(|| {
            div()
                .absolute()
                .inset_0()
                .rounded(px(RADIUS))
                .border_2()
                .border_color(rgb(self.accent()))
        });
        self.button(
            format!("calendar-day-{day}"),
            self.date(day, Skeleton::Day),
            choose,
        )
        .relative()
        .flex_1()
        .min_w_0()
        .rounded(px(RADIUS))
        .when(cell.in_month, |tile| tile.bg(rgb(self.ground())))
        .children(art)
        .children(shade)
        .child(number.child(cell.day_of_month.to_string()))
        .children(more)
        .children(chosen)
    }

    /// `CalendarMonthContent`: the chosen day and what airs on it, or when something does.
    fn day(&self) -> Div {
        let (state, cx) = (self.state, self.cx);
        let entries = state.days_by_date.get(&self.day).map(|day| &day.entries);
        let entries = entries.filter(|entries| !entries.is_empty());
        let count = match entries {
            Some(entries) => plural(
                cx,
                ["calendar_episode_count.one", "calendar_episode_count.other"],
                ["%1$d episode", "%1$d episodes"],
                entries.len() as i32,
            ),
            None if state.is_refreshing => tr(cx, "calendar_updating", "Updating…").into(),
            None => tr(cx, "calendar_day_empty", "Nothing airing").into(),
        };
        let relative = match self.day - state.today {
            0 => Some(tr(cx, "calendar_today", "Today")),
            1 => Some(tr(cx, "calendar_tomorrow", "Tomorrow")),
            -1 => Some(tr(cx, "calendar_yesterday", "Yesterday")),
            _ => None,
        };
        let count = match relative {
            Some(relative) => format!("{relative} · {count}"),
            None => count,
        };
        let ink = if self.day == state.today {
            self.accent()
        } else {
            dialog::MUTED
        };
        let head = div()
            .flex()
            .flex_col()
            .pb(px(8.))
            .child(
                words(16., 20.)
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(dialog::TEXT))
                    .child(self.date(self.day, Skeleton::Day)),
            )
            .child(small().truncate().text_color(rgb(ink)).child(count));
        let next = core::next_calendar_day_with_episodes(&state.days_by_date, self.day);
        let next = next.filter(|_| entries.is_none()).map(|next| {
            let date = self.date(next, Skeleton::ShortDay);
            let label = text(cx, "calendar_next_airing", "Next: %1$s", &[Arg::Text(&date)]);
            div().flex().child(self.chip("calendar-next-day", label, next))
        });
        let rows = entries
            .into_iter()
            .flatten()
            .map(|entry| div().py(px(4.)).child(self.row(entry)));
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(head)
            .children(rows)
            .children(next)
    }

    /// The chosen day in a pane that scrolls by itself.
    fn day_list(&self) -> Div {
        let scroll = &self.a.calendar.day_scroll;
        let list = div()
            .id("calendar-day")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(scroll);
        div()
            .relative()
            .size_full()
            .child(list.child(self.day()))
            .child(scrollbar::vertical(
                "calendar-day-bar",
                scroll,
                scrollbar::Tone::themed(self.a),
            ))
    }

    /// `calendarAgendaContent`: the days with their episodes in this many columns.
    fn days(&self, columns: usize) -> Div {
        let days = self.state.days.iter().map(|day| {
            let lines = day.entries.chunks(columns).map(|line| {
                let cells = line
                    .iter()
                    .map(|entry| div().flex_1().min_w_0().child(self.row(entry)));
                let empty = (line.len()..columns).map(|_| div().flex_1());
                div()
                    .flex()
                    .items_start()
                    .gap(px(16.))
                    .children(cells)
                    .children(empty)
            });
            div()
                .flex()
                .gap(px(12.))
                .py(px(10.))
                .child(
                    div()
                        .flex_none()
                        .w(px(52.))
                        .pt(px(4.))
                        .child(self.date_badge(day.epoch_day)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .children(lines),
                )
        });
        div().flex().flex_col().gap(px(12.)).children(days)
    }

    /// `ViewModeButton`.
    fn mode_button(&self, mode: Mode) -> Stateful<Div> {
        let (label, path, to) = if mode == Mode::Month {
            let label = tr(self.cx, "calendar_view_agenda", "Agenda");
            (label, "material:viewAgenda", Mode::Agenda)
        } else {
            let label = tr(self.cx, "calendar_view_month", "Month");
            (label, "material:calendarMonth", Mode::Month)
        };
        let run = move |v: &mut Player, cx: &mut Context<Player>| v.set_calendar_mode(to, cx);
        icon_button(
            "calendar-mode",
            label,
            icon(path, dialog::MUTED),
            self.a,
            self.cx,
            run,
        )
    }
}

fn back(a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let label = tr(cx, "action_back", "Back");
    let arrow = icon("nav-back", dialog::TEXT);
    icon_button("calendar-back", label, arrow, a, cx, Player::back_screen)
}

/// The header of the page. Its buttons on the right are there once the dates are known.
fn header(view: Option<(&View<'_, '_>, Mode)>, a: &Desktop, window: &Window, cx: &Context<Player>) -> Div {
    let (label, path) = if window.is_fullscreen() {
        let label = tr(cx, "action_exit_fullscreen", "Exit fullscreen");
        (label, "icon-fullscreen-exit")
    } else {
        (tr(cx, "action_fullscreen", "Fullscreen"), "icon-fullscreen")
    };
    let fullscreen = icon_button(
        "calendar-fullscreen",
        label,
        icon(path, dialog::TEXT),
        a,
        cx,
        |v, cx| {
            let window = v.main_window;
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, _| window.toggle_fullscreen());
            });
        },
    );
    div()
        .flex_none()
        .flex()
        .items_end()
        .justify_between()
        .px(px(PAD))
        .pb(px(4.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(back(a, cx))
                .child(
                    words(38., 42.)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(dialog::TEXT))
                        .child(tr(cx, "calendar_title", "Calendar")),
                ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .child(fullscreen)
                .children(view.map(|(view, mode)| view.mode_button(mode))),
        )
}

pub(super) fn render(
    a: &Desktop,
    (width, height): (f32, f32),
    window: &Window,
    cx: &Context<Player>,
) -> Div {
    let data = a.calendar.data.as_ref();
    let view = data.map(|data| {
        let today = data.state.today;
        let month = a.calendar.month.unwrap_or_else(|| CalendarMonth::of(today));
        View {
            state: &data.state,
            month: month.clamp(data.state.first_month, data.state.last_month),
            day: a.calendar.day.unwrap_or(today),
            a,
            cx,
        }
    });
    let page = div().size_full().flex().flex_col().pt(px(10.));
    let mode = data.map_or(Mode::Month, |data| data.mode);
    let filled = view.as_ref().filter(|view| !view.state.days_by_date.is_empty());
    let landscape = width > height;
    let wide = width.min(height) >= 600. && (landscape || mode == Mode::Agenda);
    let compact = landscape && !wide;
    let head = match &view {
        Some(view) if compact => {
            let title = || {
                words(18., 24.)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(dialog::TEXT))
                    .child(tr(cx, "calendar_title", "Calendar"))
            };
            let month = filled.filter(|_| mode == Mode::Month);
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(GAP))
                .px(px(PAD))
                .child(back(a, cx))
                .child(month.map_or_else(title, View::navigation))
                .child(view.mode_button(mode))
        }
        _ => header(view.as_ref().map(|view| (view, mode)), a, window, cx),
    };
    let page = page.child(head);
    let loading = view.as_ref().is_none_or(|view| view.state.is_loading());
    if loading {
        let turning = toast::indicator("calendar-loading", 32., Duration::ZERO, a);
        return page.child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(turning),
        );
    }
    let Some(view) = filled else {
        let message = "New episodes of series in your library and the shows you are watching appear here";
        let title = tr(cx, "calendar_empty_title", "No upcoming episodes");
        let message = tr(cx, "calendar_empty_subtitle", message);
        let card = state_card::card(title, message, a);
        return page.child(div().px(px(PAD)).pt(px(12.)).child(card));
    };
    match mode {
        Mode::Agenda if wide => page.child(agenda(view, width, cx)),
        Mode::Agenda => {
            let columns = if compact { 2 } else { 1 };
            page.child(scrolls(view.days(columns), a))
        }
        Mode::Month if landscape => {
            let gap = if wide { PANE_GAP } else { 16. };
            let pane = |grid: Div| {
                let month = div().flex_1().min_w_0().h_full().flex().flex_col();
                month
                    .when(wide, |month| {
                        month.child(view.navigation().flex_none().pb(px(20.)))
                    })
                    .child(grid)
            };
            // What the header, the weekdays and the month's name leave for the days.
            let left = if wide { DAY_PANE } else { (width - gap) / 2. };
            let cell = (width - PAD * 2. - gap - left - GAP * 6.) / 7.;
            let weeks = core::build_month_grid(
                view.month,
                first_weekday(cx),
                view.state.today,
                &view.state.days_by_date,
            );
            let weeks = weeks.chunks(7).filter(|week| week.iter().any(|day| day.in_month));
            let rows = weeks.count().max(1) as f32;
            let used = if wide { 180. } else { 100. };
            let tall = (height - used - GAP * (rows - 1.)) / rows;
            let day = if wide {
                div()
                    .flex_none()
                    .w(px(DAY_PANE))
                    .h_full()
                    .p(px(16.))
                    .rounded(px(16.))
                    .bg(rgb(shell::colors(a).background_elevated.to_rgb_u32()))
            } else {
                div().flex_1().min_w_0().h_full()
            };
            page.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(gap))
                    .px(px(PAD))
                    .pt(px(if wide { 12. } else { 8. }))
                    .pb(px(18.))
                    .child(pane(view.grid(cell > tall, None)))
                    .child(day.child(view.day_list())),
            )
        }
        Mode::Month => {
            let cell = (width - PAD * 2. - GAP * 6.) / 7.;
            let month = div()
                .flex()
                .flex_col()
                .gap(px(20.))
                .child(view.navigation())
                .child(view.grid(false, Some(cell / 0.72)))
                .child(view.day());
            page.child(scrolls(month, a))
        }
    }
}

/// The part under the header, on a page that scrolls as a whole.
fn scrolls(content: Div, a: &Desktop) -> Div {
    let scroll = &a.calendar.day_scroll;
    let list = div()
        .id("calendar-page")
        .size_full()
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(scroll)
        .child(content.px(px(PAD)).pt(px(8.)).pb(px(18.)));
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .child(list)
        .child(scrollbar::vertical(
            "calendar-bar",
            scroll,
            scrollbar::Tone::themed(a),
        ))
}

/// `AgendaRows`: a row of cards for each day, of which only those near the window are drawn.
fn agenda(view: &View<'_, '_>, width: f32, cx: &Context<Player>) -> Div {
    let a = view.a;
    let poster = a.data.as_ref().map_or(126, |d| d.poster.width_dp).clamp(64, 320);
    let wide = (poster as f32 * 180. / 110. * 1.2).round();
    let tall = (wide / 1.77).round();
    let (pitch, scroll) = (tall + 40., a.calendar.agenda.clone());
    let focus = view.state.focus_day_index;
    let weak = cx.weak_entity();
    if !a.calendar.placed {
        scroll.scroll_to_item_strict(focus, gpui::ScrollStrategy::Top);
        let weak = weak.clone();
        cx.spawn(async move |_, cx| {
            let _ = weak.update(cx, |v, _| v.app().calendar.placed = true);
        })
        .detach();
    }
    let list = uniform_list("calendar-agenda", view.state.days.len(), move |rows, _, app| {
        weak.update(app, |v, cx| {
            let cx = &*cx;
            let Some(a) = v.desktop.as_ref() else {
                return vec![];
            };
            let Some(data) = &a.calendar.data else {
                return vec![];
            };
            let view = View {
                state: &data.state,
                month: data.state.first_month,
                day: data.state.today,
                a,
                cx,
            };
            rows.filter_map(|n| data.state.days.get(n))
                .map(|day| {
                    let cards = day.entries.iter().map(|entry| view.card(entry, wide, tall));
                    let cards = div().flex().gap(px(12.)).px(px(12.)).h(px(tall)).children(cards);
                    let shelf = a.calendar.shelves.shelf(
                        SharedString::from(format!("agenda-{}", day.epoch_day)),
                        ShelfKey::Collection(format!("agenda-{}", day.epoch_day)),
                        cards,
                        &a.calendar.agenda.0.borrow().base_handle,
                        12.,
                        view.ground(),
                        cx.listener(|_, _, _, cx| cx.notify()),
                    );
                    div()
                        .h(px(pitch))
                        .w(px(width))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_none()
                                .ml(px(PAD))
                                .w(px(DATE))
                                .child(view.date_badge(day.epoch_day)),
                        )
                        .child(div().flex_1().min_w_0().child(shelf))
                })
                .collect()
        })
        .unwrap_or_default()
    })
    .track_scroll(&scroll)
    .size_full();
    let bar = scrollbar::vertical("calendar-agenda-bar", &scroll, scrollbar::Tone::themed(a));
    div()
        .relative()
        .flex_1()
        .min_h_0()
        // 12 px, of which each row brings 10: half of the gap is above it.
        .pt(px(2.))
        .child(list)
        .child(bar)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_episodes_own_picture_is_blurred_until_it_was_watched() {
        let mut entry = CalendarEntry {
            key: "a".into(),
            background: Some("wide".into()),
            ..Default::default()
        };
        entry.episode.thumbnail = Some("own".into());
        let mut state = core::build_calendar_ui_state(
            &[],
            0,
            false,
            true,
            &core::CalendarArtwork {
                blur_unwatched_episodes: true,
                use_episode_thumbnails: true,
            },
            |_| false,
        );
        assert_eq!(artwork(&entry, &state), (Some("own"), true));
        state.watched_keys.insert("a".into());
        assert_eq!(artwork(&entry, &state), (Some("own"), false));
        state.watched_keys.clear();
        state.use_episode_thumbnails = false;
        assert_eq!(artwork(&entry, &state), (Some("wide"), false));
        entry.background = None;
        assert_eq!(artwork(&entry, &state), (Some("own"), true));
    }
}
